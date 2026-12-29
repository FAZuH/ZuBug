// The five zboard_* tools.
import { BoardError, messageID, plainName, nameOf, type InboxItem, type Message } from "../../lib/board.js"
import { flatten, readable, titleOf, when } from "../../lib/notices.js"
import type { SessionState } from "../../lib/state.js"
import { postMessage } from "../../lib/tasks.js"
import type { Watcher } from "../../lib/watcher.js"
import type { PluginContextLike, RegistrationLike } from "../server.js"
import { act, childAct, claim } from "./actions.js"
import type { CampaignLabel } from "./board.js"
import { waitedFor } from "./checks.js"
import { channelOf, create } from "./create.js"
import { explain } from "./errors.js"
import type { Front, FrontSession } from "./front.js"
import { unmention } from "./guard.js"
import { listOf, optional, required, wholeNumber, type Input } from "./input.js"
import type { ClaimHooks } from "./late.js"
import { involved, programChannel, PROGRAMS, type Programs } from "./program.js"
import { actorOf } from "./names.js"
import { fence } from "./settings.js"
import { byUrgency, isCoordinator, isReviewAssistant, label, listTasks, ranOut, readTask, taskLine } from "./tasks.js"
import type { BoardTimes } from "./times.js"
import { ensureTie, type Tie } from "./ties.js"

export interface ToolContext {
  watcher: Watcher
  front: Front
  save: () => Promise<void>
  join: (sessionID: string) => Promise<{ session: FrontSession; entry: SessionState }>
  lookup: (hunt: string) => Promise<{ id: string; program: string }>
  now: () => number
  times: () => Promise<BoardTimes>
  machine: string
  hooks: ClaimHooks
  programs: Programs
  token: () => string | undefined
  log: (error: unknown) => void
  /** Set on a machine that takes campaign work. */
  campaignLabel?: CampaignLabel
  /** Work in a campaign session resets its consecutive wake count. */
  worked: (sessionID: string) => Promise<void>
  /** Injects a message into a session, optionally steering a running turn. */
  synthetic: (input: {
    sessionID: string
    description?: string
    text: string
    metadata?: Record<string, unknown>
    resume?: boolean
    delivery?: "steer" | "queue"
  }) => Promise<unknown>
  /** Added below: the thread as text, marked read. */
  thread: (as: string, id: string, query?: { limit?: number; after?: string }) => Promise<string>
}

const ACTIONS = ["create", "claim", "renew", "release", "complete", "fail", "block", "unblock", "reopen", "assign", "cancel"]
const SCHEMA_ACTIONS = [...ACTIONS, "request"]
const ASSISTANT_ACTIONS = ["claim", "renew", "release", "complete", "fail"]
const CHILD_ACTIONS = ["renew", "release", "request"]
const COORDINATOR_ACTIONS = ["create", "release"]
const STATES = ["open", "waiting", "ready", "claimed", "blocked", "completed", "failed", "canceled", "all"]
// The actions a program's channel is told about, and the word for each.
const TOLD: Record<string, string> = { complete: "done", release: "released", block: "blocked" }
const STATE_AFTER: Record<string, string> = { complete: "completed", release: "ready", block: "blocked" }

const WHERE = "This is the ZuBug board: hunt work goes here. To talk to the chief or other projects use board_*."

const text = { type: "string" }
const ID = { type: "string", description: "The task or thread number, such as 14; never a program ref." }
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

  /** What a task action means for the program channel. The action counts even when this fails. */
  const tellProgram = async (session: FrontSession, entry: SessionState, action: string, id: string, before?: Message): Promise<string> => {
    const { programs } = given
    try {
      // Joining or leaving may fail; the post about the task still goes out, and a poll tries again.
      const { posts } = await programs.sync(session, entry).catch((error: unknown) => {
        given.log(new Error(`program channel: ${explain(error)}`))
        return { posts: [] }
      })
      const task = id && action === "claim" ? await readTask(client, entry.name, id) : before
      const program = task && label(task, "program")
      if (!task || !program) return programs.catchUpText(posts)
      const channel = programChannel(program)
      if (action === "claim" && involved(session))
        await programs.announce(entry.name, channel, `${programs.taskName(task)} taken.`)
      if (TOLD[action] && involved(session) && (await readTask(client, entry.name, id)).task?.state === STATE_AFTER[action])
        await programs.announce(entry.name, channel, `${programs.taskName(task)} ${TOLD[action]}.`)
      return programs.catchUpText(posts)
    } catch (error) {
      given.log(new Error(`program channel: ${explain(error)}`))
      return ""
    }
  }

  const task = async (
    sessionID: string,
    session: FrontSession,
    entry: SessionState,
    input: Input,
    tie: Awaited<ReturnType<typeof ensureTie>>,
  ) => {
    const action = optional(input.action) ?? ""
    if (session.parent !== undefined) {
      if (!CHILD_ACTIONS.includes(action))
        throw new Error("A subagent may only renew or release its task, or request another from its parent.")
      if (!tie) throw new Error("You have no task from your parent. Ask your parent for a task.")
      const before =
        TOLD[action]
          ? await given.programs.holding(sessionID, entry, messageID(input.id), action).catch(() => undefined)
          : undefined
      const answer = await childAct(context, sessionID, session, entry, tie, action, input)
      const more = await tellProgram(session, entry, action, answer.id, before)
      return { content: answer.content + more, title: `ZuBug task ${answer.id ? `#${answer.id}` : action}` }
    }
    if (!ACTIONS.includes(action)) throw new Error(`action must be one of: ${ACTIONS.join(", ")}`)
    const assistant = isReviewAssistant(session)
    if (assistant && !ASSISTANT_ACTIONS.includes(action))
      throw new Error("The review assistant may only claim, renew, release, complete and fail a task.")
    if (isCoordinator(session) && !COORDINATOR_ACTIONS.includes(action))
      throw new Error(
        "The campaign coordinator may only create tasks and release tasks whose claim ran out; hunting sessions claim and run them.",
      )
    if (isCoordinator(session) && action === "release") {
      const id = messageID(input.id)
      const task = await readTask(client, entry.name, id)
      const wanted = await context.campaignLabel?.(sessionID)
      if (!wanted || wanted.key === "" || label(task, wanted.key) !== wanted.value)
        throw new Error(`#${id} is not a task of your campaign, so the coordinator cannot release it.`)
      if (!ranOut(task))
        throw new Error(`#${id} is not a task whose claim ran out; the coordinator may only release tasks whose claim ran out.`)
    }
    if (assistant && action !== "claim") {
      const id = messageID(input.id)
      if (!entry.claims.some((claim) => claim.task === id))
        throw new Error(`The review assistant may only ${action} a task it holds, not #${id}.`)
    }
    const before =
      TOLD[action]
        ? await given.programs.holding(sessionID, entry, messageID(input.id), action).catch(() => undefined)
        : undefined
    const answer =
      action === "create"
        ? await create(context, entry, input, await context.campaignLabel?.(sessionID))
        : action === "claim"
          ? await claim(context, session, entry, input, await context.campaignLabel?.(sessionID))
          : await act(context, sessionID, session, entry, action, input)
    if (action === "create" || action === "claim") await given.worked(sessionID)
    const more = action === "create" ? "" : await tellProgram(session, entry, action, answer.id, before)
    return { content: answer.content + more, title: `ZuBug task ${answer.id ? `#${answer.id}` : action}` }
  }

  const tasks = async (
    session: FrontSession,
    entry: SessionState,
    input: Input,
    tie: Awaited<ReturnType<typeof ensureTie>>,
  ) => {
    const me = entry.name
    const kind = optional(input.kind)
    const state = optional(input.state) ?? "open"
    if (!STATES.includes(state)) throw new Error(`state must be one of: ${STATES.join(", ")}`)
    if (input.wake === true && session.parent)
      throw new Error("A subagent cannot be woken: it ends with its turn. Leave wake to the session that started you.")
    if (input.wake === true && !kind) throw new Error("wake needs a kind: the sort of task to be woken for")
    if (session.parent !== undefined && !tie)
      throw new Error("You have no task from your parent. Ask your parent for a task.")
    const hunt = optional(input.hunt) ? (await lookup(optional(input.hunt)!)).id : undefined
    const wantedMachine = optional(input.machine)?.toLowerCase()
    const active = session.parent !== undefined ? tie : undefined
    const program = active ? active.tie.program : optional(input.program)
    const found = (
      await listTasks(client, me, state === "open" ? undefined : state, { hunt, kind, program })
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
      .filter((one) => {
        if (!active) return true
        if (active.tie.program) return label(one, "program") === active.tie.program
        return one.id === active.tie.task
      })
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

  const write = async (
    sessionID: string,
    session: FrontSession,
    entry: SessionState,
    input: Input,
    tie: Awaited<ReturnType<typeof ensureTie>>,
  ) => {
    const me = entry.name
    const assistant = isReviewAssistant(session)
    let body = required(input, "text", "what to say")
    const toInputs = listOf(input.to)
    const replyTo = optional(input.reply_to)
    const program = optional(input.program)
    if (session.parent !== undefined) {
      if (!tie) throw new Error("You have no task from your parent. Ask your parent for a task.")
      if (toInputs.length > 0)
        throw new Error("A subagent may post only in its task thread or its program channel: no to.")
      if (optional(input.hunt) !== undefined)
        throw new Error("A subagent may post only in its task thread or its program channel.")
      if (program !== undefined && program !== tie.tie.program)
        throw new Error("A subagent may post only in its task thread or its program channel.")
      if (replyTo !== undefined) {
        const id = messageID(replyTo)
        const channel = (await readTask(client, me, id)).channel
        const own = id === tie.tie.task
        const inProgram = tie.tie.program !== undefined && channel === programChannel(tie.tie.program)
        if (!own && !inProgram)
          throw new Error("A subagent may post only in its task thread or its program channel.")
      }
    }
    if (assistant) {
      if (toInputs.length > 0 || optional(input.hunt) !== undefined || program !== undefined)
        throw new Error("The review assistant may post only a reply to a task it holds: no to, hunt or program.")
      if (!replyTo) throw new Error("The review assistant may post only a reply to a task it holds.")
      const id = messageID(replyTo)
      const held = entry.claims.some(
        (claim) => claim.task === id && !claim.lapsed && Date.parse(claim.until) > given.now(),
      )
      if (!held) throw new Error("The review assistant may post only a reply to a task it holds.")
      body = unmention(body)
    }
    const to = toInputs.map((name) => actorOf(plainName(name)))
    if (!replyTo && !optional(input.hunt) && !program)
      throw new Error("zboard_post needs reply_to (answer a thread), hunt or program (start one)")
    const target = replyTo
      ? { re: messageID(replyTo) }
      : { channel: program ? programChannel(program) : channelOf((await lookup(optional(input.hunt)!)).id) }
    const channel = target.channel ?? (await readTask(client, me, target.re!)).channel
    if (channel.startsWith(PROGRAMS)) await given.programs.require(sessionID, session, entry, channel)
    const { message, unknown } = await postMessage(client, me, target, body, to)
    await given.worked(sessionID)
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
    const tie = session.parent !== undefined ? await ensureTie(context, sessionID, session) : undefined
    if (isReviewAssistant(session) && name === "zboard_inbox")
      throw new Error("The review assistant has no inbox: read a thread with zboard_read, or wait for a review-ask wake.")
    if (isReviewAssistant(session) && name === "zboard_read" && input.follow !== undefined)
      throw new Error("The review assistant may not follow threads: it is woken only for review-ask tasks.")
    if (name === "zboard_task") return given.programs.during(entry.name, () => task(sessionID, session, entry, input, tie))
    if (name === "zboard_tasks") return tasks(session, entry, input, tie)
    if (name === "zboard_post") return write(sessionID, session, entry, input, tie)
    if (name === "zboard_inbox") return inbox(entry, input)
    const id = messageID(input.id)
    if (session.parent !== undefined) {
      if (!tie) throw new Error("You have no task from your parent. Ask your parent for a task.")
      const channel = (await readTask(client, entry.name, id)).channel
      const own = id === tie.tie.task
      const inProgram = tie.tie.program !== undefined && channel === programChannel(tie.tie.program)
      if (!own && !inProgram)
        throw new Error("A subagent may read only its task thread and its program channel.")
    }
    // Before reading, so that nothing written in between goes unheard.
    if (typeof input.follow === "boolean")
      await client.post(entry.name, input.follow ? "/me/inbox/follow" : "/me/inbox/unfollow", { thread: id })
    const after = optional(input.after)
    const content = await thread(entry.name, id, {
      limit: wholeNumber(input, "limit", 1, 100),
      after: after === undefined ? undefined : messageID(after),
    })
    // Only a note: a failed look must not cost the read.
    const quiet =
      input.follow === true &&
      (await readTask(client, entry.name, id).then((message) => message.channel.startsWith(PROGRAMS), () => false))
    return {
      content: quiet
        ? `${content}\nReplies in a program channel's thread wake nobody, and reach you only while you hold a task of that program. A mention still wakes.`
        : content,
      title: `ZuBug #${id}`,
    }
  }

  // Calls of one step run at once. These wait for the ones called before them.
  const inTurn = <T>(sessionID: string, run: () => Promise<T>): Promise<T> => {
    const next = (front.turns.get(sessionID) ?? Promise.resolve()).then(run)
    front.turns.set(sessionID, next.catch(() => undefined))
    return next
  }

  const tool = (name: string, description: string, properties: Record<string, unknown>, needed: string[] = []) => ({
    name,
    description: `${description} ${WHERE}`,
    input: { type: "object", properties, ...(needed.length > 0 ? { required: needed } : {}), additionalProperties: false },
    // A direct tool: the pause gate must see the call and its action, not Code Mode's `execute`.
    options: { codemode: false },
    async execute(input: unknown, call: { sessionID: string }) {
      try {
        const sessionID = String(call.sessionID)
        const run = () => show(name, sessionID, (input ?? {}) as Input)
        const { content, title } = await (name === "zboard_task" || name === "zboard_post" ? inTurn(sessionID, run) : run())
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
        "Work with a hunt task. create: needs hunt, kind and text; the same hunt, kind, finding, focus and round give the same task. claim: by id, or the next ready one of a kind. renew: hold it longer, or extend a block. release, complete, fail, block: end your claim, or your subagent's, with a note. unblock, reopen, assign, cancel: tidy up. request: subagent only, ask your parent for another task of the same program.",
        {
          action: { type: "string", enum: SCHEMA_ACTIONS },
          id: ID,
          note: { type: "string", description: "Result, reason or where you stopped. Required for release, complete, fail, block and cancel. renew: shown as progress or in the block's reply" },
          lease: { type: "integer", description: "claim, renew: seconds, 30 to 3600. Default the board's claim length" },
          hours: { type: "integer", description: "block, renew on a blocked task: hours, 1 to 720. Default the board's block length" },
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
        "Post on the board: a reply with reply_to, or a new thread with hunt or program. A reply wakes everyone in the thread, except in a program's channel, where only a name in \"to\" wakes. No credentials, tokens or pasted target responses.",
        {
          text: { type: "string", description: "Markdown. The first line is the title of a new thread" },
          reply_to: ID,
          hunt: { type: "string", description: "Start a thread in this hunt's channel" },
          program: { type: "string", description: "<platform>/<handle>: tell the others holding a task of this program. Only for one you hold a task of, or your campaign's program" },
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
          follow: { type: "boolean", description: "true: be woken by later replies, except in a program's channel; false: no longer" },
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
