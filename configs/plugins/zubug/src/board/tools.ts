// The five zboard_* tools.
import { BoardError, messageID, plainName, nameOf, type InboxItem, type Message } from "../../lib/board.js"
import { flatten, readable, titleOf, when } from "../../lib/notices.js"
import type { SessionState } from "../../lib/state.js"
import { postMessage } from "../../lib/tasks.js"
import type { Watcher } from "../../lib/watcher.js"
import type { PluginContextLike, RegistrationLike } from "../server.js"
import { act, claim } from "./actions.js"
import { waitedFor } from "./checks.js"
import { channelOf, create } from "./create.js"
import { explain } from "./errors.js"
import type { Front, FrontSession } from "./front.js"
import { listOf, optional, required, wholeNumber, type Input } from "./input.js"
import type { ClaimHooks } from "./late.js"
import { actorOf } from "./names.js"
import { fence } from "./settings.js"
import { byUrgency, label, listTasks, taskLine } from "./tasks.js"

export interface ToolContext {
  watcher: Watcher
  front: Front
  save: () => Promise<void>
  join: (sessionID: string) => Promise<{ session: FrontSession; entry: SessionState }>
  lookup: (hunt: string) => Promise<{ id: string; program: string }>
  now: () => number
  machine: string
  hooks: ClaimHooks
  token: () => string | undefined
  /** Added below: the thread as text, marked read. */
  thread: (as: string, id: string, query?: { limit?: number; after?: string }) => Promise<string>
}

const ACTIONS = ["create", "claim", "renew", "release", "complete", "fail", "block", "unblock", "reopen", "assign", "cancel"]
const STATES = ["open", "waiting", "ready", "claimed", "blocked", "completed", "failed", "canceled", "all"]
const WHERE = "This is the ZuBug board: hunt work goes here. To talk to the chief or other projects use board_*."

const text = { type: "string" }
const ID = { type: "string", description: "The task or thread number, such as 14" }
const texts = { type: "array", items: text }

function claimedCounts(tasks: Message[]): string {
  const count = (key: string): string => {
    const totals = new Map<string, number>()
    for (const task of tasks) {
      const value = label(task, key) ?? "unknown"
      totals.set(value, (totals.get(value) ?? 0) + 1)
    }
    return [...totals].map(([value, total]) => `${value} ${total}`).join(", ")
  }
  return tasks.length === 0 ? "Claimed now: none." : `Claimed now: ${tasks.length}. Per program: ${count("program")}. Per machine: ${count("machine")}.`
}

const post = (message: Message): string => {
  const sender = nameOf(message.by.actor)
  const body = message.deleted ? "(deleted)" : readable(message.text)
  return `#${message.id} ${sender}, ${when(message.createdAt)}:\n${body}`
}

export async function addTools(ctx: PluginContextLike, given: Omit<ToolContext, "thread">): Promise<RegistrationLike> {
  const { watcher, front, save, join, lookup, machine } = given
  const { client } = watcher

  // Reads what was shown and nothing later, so a later reply still wakes.
  const markRead = async (as: string, root: Message, replies: Message[]): Promise<void> => {
    try {
      const { item } = await client.post<{ item: InboxItem }>(as, "/me/inbox/read", { id: replies.at(-1)?.id ?? root.id })
      if (replies.length === 0 && item.last.id !== root.id)
        await client.post(as, "/me/inbox/read", { id: item.last.id, unread: true })
    } catch (error) {
      if (!(error instanceof BoardError && error.code === "not_in_inbox")) throw error
    }
  }

  const thread: ToolContext["thread"] = async (as, id, { limit = 30, after } = {}) => {
    const { message, replies } = await client.get<{ message: Message; replies: Message[] }>(as, `/messages/${id}`, {
      limit,
      after,
    })
    await markRead(as, message, replies)
    const about = message.task ? `${taskLine(message)}\n` : `#${message.id} in ${message.channel}\n`
    const shown = after ? replies : [message, ...replies]
    return fence(`${about}\n${shown.map(post).join("\n\n")}`)
  }
  const context: ToolContext = { ...given, thread }

  const task = async (sessionID: string, entry: SessionState, input: Input) => {
    const action = optional(input.action) ?? ""
    if (!ACTIONS.includes(action)) throw new Error(`action must be one of: ${ACTIONS.join(", ")}`)
    const answer =
      action === "create"
        ? await create(context, entry, input)
        : action === "claim"
          ? await claim(context, entry, input)
          : await act(context, sessionID, entry, action, input)
    return { content: answer.content, title: `ZuBug task ${answer.id ? `#${answer.id}` : action}` }
  }

  const tasks = async (session: FrontSession, entry: SessionState, input: Input) => {
    const me = entry.name
    const kind = optional(input.kind)
    const state = optional(input.state) ?? "open"
    if (!STATES.includes(state)) throw new Error(`state must be one of: ${STATES.join(", ")}`)
    if (input.wake === true && session.parent)
      throw new Error("A subagent cannot be woken: it ends with its turn. Leave wake to the session that started you.")
    if (input.wake === true && !kind) throw new Error("wake needs a kind: the sort of task to be woken for")
    const hunt = optional(input.hunt) ? (await lookup(optional(input.hunt)!)).id : undefined
    const wantedMachine = optional(input.machine)?.toLowerCase()
    const found = (
      await listTasks(client, me, state === "open" ? undefined : state, { hunt, kind, program: optional(input.program) })
    )
      .filter((one) =>
        wantedMachine === undefined
          ? true
          : [label(one, "machine"), label(one, "for-machine")].some((name) => name?.toLowerCase() === wantedMachine),
      )
      .filter(
        (one) =>
          input.mine !== true ||
          [one.task!.claim?.actor, one.task!.for, one.task!.by].some((actor) => actor && nameOf(actor) === me),
      )
      .sort(byUrgency)
    const limit = wholeNumber(input, "limit", 1, 500) ?? 50
    const lines = found.slice(0, limit).map(taskLine)
    if (found.length === 0) lines.push(`No ${state === "all" ? "" : `${state} `}tasks match.`)
    if (found.length > limit) lines.push(`${found.length - limit} more: raise limit or narrow the list.`)

    const notes: string[] = []
    if (typeof input.wake === "boolean") {
      session.waits = session.waits.filter((wait) => kind !== undefined && wait.kind !== kind)
      if (input.wake) {
        session.waits.push({ kind: kind!, ...(hunt ? { hunt } : {}) })
        // What this answer lists is no news any more.
        const listed = new Set(found.slice(0, limit).map((one) => one.id))
        const ready = await listTasks(client, me, "ready", { kind, hunt })
        session.announced = [...new Set([...session.announced, ...waitedFor(session, ready, machine)
          .filter(({ task }) => listed.has(task.id))
          .map(({ key }) => key)])]
        notes.push(`You are woken when another ${kind} task becomes ready. End your turn instead of polling.`)
      } else notes.push(kind ? `No longer woken for ${kind}.` : "No longer woken for any kind.")
      await save()
    }
    const claimed = claimedCounts(await listTasks(client, me, "claimed"))
    return {
      // The counts name programs and machines from labels, which any agent writes.
      content: [fence(lines.join("\n")), ...notes, fence(claimed)].join("\n"),
      title: "ZuBug tasks",
    }
  }

  const write = async (entry: SessionState, input: Input) => {
    const me = entry.name
    const body = required(input, "text", "what to say")
    const to = listOf(input.to).map((name) => actorOf(plainName(name)))
    const replyTo = optional(input.reply_to)
    if (!replyTo && !optional(input.hunt)) throw new Error("zboard_post needs reply_to (answer a thread) or hunt (start one)")
    const target = replyTo ? { re: messageID(replyTo) } : { channel: channelOf((await lookup(optional(input.hunt)!)).id) }
    const { message, unknown } = await postMessage(client, me, target, body, to)
    const where = replyTo ? `thread #${message.re}` : message.channel
    const plain = unknown.length > 0 ? ` Not known on the board, so plain text: ${unknown.join(", ")}; name them in "to".` : ""
    return { content: `Posted #${message.id} in ${where}.${plain}`, title: "ZuBug post" }
  }

  const inbox = async (entry: SessionState, input: Input) => {
    const all = input.all === true
    const { items } = await client.get<{ items: InboxItem[] }>(entry.name, "/me/inbox", {
      unread: all ? undefined : "true",
      limit: 30,
    })
    const lines = items.map(
      (item) =>
        `#${item.thread} ${item.first.channel}: ${titleOf(item.first)} (${item.unread} unread, latest from ${nameOf(item.last.by.actor)}: ${flatten(readable(item.last.text)).slice(0, 120)})`,
    )
    return {
      content: lines.length > 0 ? fence(lines.join("\n")) : all ? "No threads yet." : "No threads with news.",
      title: "ZuBug inbox",
    }
  }

  const show = async (name: string, sessionID: string, input: Input) => {
    const { session, entry } = await join(sessionID)
    if (name === "zboard_task") return task(sessionID, entry, input)
    if (name === "zboard_tasks") return tasks(session, entry, input)
    if (name === "zboard_post") return write(entry, input)
    if (name === "zboard_inbox") return inbox(entry, input)
    const id = messageID(input.id)
    // Before reading, so that nothing written in between goes unheard.
    if (typeof input.follow === "boolean")
      await client.post(entry.name, input.follow ? "/me/inbox/follow" : "/me/inbox/unfollow", { thread: id })
    const after = optional(input.after)
    const content = await thread(entry.name, id, {
      limit: wholeNumber(input, "limit", 1, 100),
      after: after === undefined ? undefined : messageID(after),
    })
    return { content, title: `ZuBug #${id}` }
  }

  const tool = (name: string, description: string, properties: Record<string, unknown>, needed: string[] = []) => ({
    name,
    description: `${description} ${WHERE}`,
    input: { type: "object", properties, ...(needed.length > 0 ? { required: needed } : {}), additionalProperties: false },
    // A direct tool: the pause gate must see the call and its action, not Code Mode's `execute`.
    options: { codemode: false },
    async execute(input: unknown, call: { sessionID: string }) {
      try {
        const { content, title } = await show(name, String(call.sessionID), (input ?? {}) as Input)
        return { content, metadata: { title } }
      } catch (error) {
        const secret = given.token()
        const said = explain(error)
        throw new Error(secret ? said.replaceAll(secret, "[token]") : said)
      }
    },
  })

  return ctx.tool.transform((editor) => {
    for (const definition of [
      tool(
        "zboard_task",
        "Work with a hunt task. create: needs hunt, kind and text; the same hunt, kind, finding, focus and round give the same task. claim: by id, or the next ready one of a kind. renew: hold it longer. release, complete, fail, block: end your claim, or your subagent's, with a note. unblock, reopen, assign, cancel: tidy up.",
        {
          action: { type: "string", enum: ACTIONS },
          id: ID,
          note: { type: "string", description: "Result, reason or where you stopped. Required for release, complete, fail, block and cancel. renew: shown as progress" },
          lease: { type: "integer", description: "claim, renew: seconds, 30 to 3600. Default 3600" },
          hunt: { type: "string", description: "create, claim by kind: the hunt id" },
          kind: { type: "string", description: "create, claim: the sort of work, such as poc-video" },
          text: { type: "string", description: "create: what is to be done, first line as the title" },
          parts: { ...texts, description: "create: 2 to 20 part texts; the whole task needs them all" },
          needs: { ...texts, description: "create: numbers of tasks that must be completed first" },
          for: { type: "string", description: "create, assign: the agent who should do it. Empty: anyone" },
          machine: { type: "string", description: "create: the machine whose files the work needs" },
          priority: { type: "string", enum: ["high", "normal", "low"] },
          focus: { type: "string", description: "create: a short slug" },
          finding: { type: "string", description: "create: <platform>/<handle>/<slug>, if the task is about one" },
          round: { type: "integer", description: "create: do finished work again, from 2" },
        },
        ["action"],
      ),
      tool(
        "zboard_tasks",
        "List hunt tasks, open ones by default, and how many are claimed. wake with a kind: be woken when another task of that kind becomes ready.",
        {
          hunt: text,
          program: { type: "string", description: "<platform>/<handle>" },
          kind: text,
          state: { type: "string", enum: STATES },
          machine: text,
          mine: { type: "boolean", description: "Only tasks you hold, made or are meant for" },
          limit: { type: "integer" },
          wake: { type: "boolean", description: "true: wake me for this kind. false: no longer" },
        },
      ),
      tool(
        "zboard_post",
        "Post on the board: a reply with reply_to, or a new thread in a hunt's channel with hunt. A reply wakes everyone in the thread.",
        {
          text: { type: "string", description: "Markdown. The first line is the title of a new thread" },
          reply_to: ID,
          hunt: { type: "string", description: "Start a thread in this hunt's channel" },
          to: { ...texts, description: "Agent names to wake" },
        },
        ["text"],
      ),
      tool(
        "zboard_read",
        "Read a task or thread and mark what it shows as read.",
        {
          id: ID,
          limit: { type: "integer", description: "Newest replies to show. Default 30" },
          after: { type: "string", description: "Only replies after this number" },
          follow: { type: "boolean", description: "true: be woken by later replies; false: no longer" },
        },
        ["id"],
      ),
      tool("zboard_inbox", "List the threads that have news for you.", {
        all: { type: "boolean", description: "Also the ones you have read" },
      }),
    ])
      editor.add(definition as never)
  })
}
