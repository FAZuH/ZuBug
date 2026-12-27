// The actions of zboard_task on a task that exists.
import { BoardError, errorMessage, messageID, nameOf, plainName, type BoardClient, type Message } from "../../lib/board.js"
import { when } from "../../lib/notices.js"
import type { SessionState } from "../../lib/state.js"
import { postMessage, type Told } from "../../lib/tasks.js"
import type { Watcher } from "../../lib/watcher.js"
import { explain } from "./errors.js"
import type { FrontSession } from "./front.js"
import { optional, required, wholeNumber, type Input } from "./input.js"
import { endedChange, progressLabel, releasedChange, unclaimedChange, writeLabels, type Change } from "./labels.js"
import { ClaimOver, type ClaimHooks } from "./late.js"
import { unmention } from "./guard.js"
import { actorOf } from "./names.js"
import { fence, REVIEW_ASK, SOURCE } from "./settings.js"
import { blockEnded, blockedKind, byUrgency, claimedBy, holderOf, isOperatorAsk, isReviewAssistant, label, listTasks, nameLabel, ranOut, readTask, takeable } from "./tasks.js"
import { addPending, endTie, withClaimLock, type Tie } from "./ties.js"
import type { BoardTimes } from "./times.js"
import type { ToolContext } from "./tools.js"

const leaseOf = (input: Input, times: BoardTimes): number => wholeNumber(input, "lease", 30, 3600) ?? times.claimMinutes * 60
const hoursOf = (input: Input): number | undefined => wholeNumber(input, "hours", 1, 720)

/** Sets or extends a block's end on the server; `undefined` when the server has no such route (old server). */
async function setBlockEnd(
  context: ToolContext,
  as: string,
  id: string,
  hours: number | undefined,
): Promise<string | undefined> {
  try {
    const answer = await context.watcher.client.post<{ until?: unknown }>(
      as,
      `/tasks/${id}/block-until`,
      hours === undefined ? {} : { hours },
    )
    if (typeof answer?.until === "string" && Number.isFinite(Date.parse(answer.until))) return answer.until
    throw new Error(`The board did not say when the block on #${id} ends.`)
  } catch (error) {
    if (error instanceof BoardError && error.status === 404) return undefined
    throw error
  }
}

/** Records the lease the board actually gave, which a lower claim setting may have shortened. */
async function rememberLease(context: ToolContext, entry: SessionState, id: string, started: number): Promise<void> {
  const claim = entry.claims.find((one) => one.task === id)
  if (!claim) return
  claim.lease = Math.max(1, Math.round((Date.parse(claim.until) - started) / 1000))
  await context.watcher.save()
}

const waiting = (id: string, { told, failed }: Told): string =>
  failed !== undefined
    ? ` But the reply that tells the others was not posted (${failed}): post it yourself with zboard_post({"reply_to":"${id}","text":"..."}).`
    : told.length > 0
      ? ` ${told.join(" and ")} will be told.`
      : ""

/** The label writes of one action, and what the answer must add when one failed. */
async function relabel(context: ToolContext, as: string, id: string, ...changes: Change[]): Promise<string> {
  const warnings: string[] = []
  for (const change of changes) {
    const warning = await writeLabels(context.watcher.client, as, id, change)
    if (warning) warnings.push(warning)
  }
  const claimed = context.hooks.warnings.get(id)
  if (claimed) warnings.push(claimed)
  context.hooks.warnings.delete(id)
  return warnings.map((warning) => ` ${warning}`).join("")
}

function checkMachine(context: ToolContext, task: Message): void {
  const wanted = label(task, "for-machine")
  if (wanted && wanted.toLowerCase() !== context.machine.toLowerCase())
    throw new Error(`#${task.id} needs files on the machine ${nameLabel(task, "for-machine", "it names")}, and this is ${context.machine}. Leave it to an agent there.`)
}

export async function claim(
  context: ToolContext,
  session: FrontSession,
  entry: SessionState,
  input: Input,
  /** A campaign session takes only tasks carrying this label. */
  only?: { key: string; value: string },
): Promise<{ id: string; content: string }> {
  const { watcher, machine } = context
  const wantedLabel = (task: Message): boolean => !only || (only.key !== "" && label(task, only.key) === only.value)
  const me = entry.name
  const tasks = watcher.tasks(entry)
  const lease = leaseOf(input, await context.times())
  const wanted = optional(input.id)
  const assistant = isReviewAssistant(session)
  let got: { task: Message; claim: { until: string } } | null = null
  let started = context.now()

  if (wanted !== undefined) {
    const id = messageID(wanted)
    const task = await readTask(watcher.client, me, id)
    checkMachine(context, task)
    if (!wantedLabel(task)) throw new Error(`#${id} is not a task of your campaign, so it cannot be claimed here.`)
    if (assistant && !isOperatorAsk(task)) throw new Error(`The review assistant can claim only review-ask tasks made by the operator, not #${id}.`)
    started = context.now()
    got = await tasks.claim(id, { channel: entry.channel, lease })
  } else {
    const kind = optional(input.kind)
    if (!kind) throw new Error("claim needs an id, or a kind to take the next ready task of")
    if (assistant && kind !== REVIEW_ASK) throw new Error("The review assistant can claim only review-ask tasks made by the operator.")
    const hunt = optional(input.hunt) ? (await context.lookup(optional(input.hunt)!)).id : undefined
    const ready = await listTasks(watcher.client, me, "ready", { kind, hunt })
    const candidates = (assistant ? ready.filter(isOperatorAsk) : ready).filter(wantedLabel)
    for (const task of candidates.filter((task) => takeable(task, me, machine)).sort(byUrgency)) {
      try {
        started = context.now()
        got = await tasks.claim(task.id, { channel: entry.channel, lease })
        break
      } catch (error) {
        // Another agent was faster.
        if (!(error instanceof BoardError && error.status === 409)) throw error
      }
    }
    if (!got) {
      const left = candidates.filter(ranOut)
      const names = left.map((task) => `#${task.id} (${claimedBy(task)})`).join(", ")
      const ended = ready.filter(blockEnded).filter(wantedLabel)
      const endedNames = ended.map((task) => `#${task.id}`).join(", ")
      return {
        id: "",
        content: `No ${kind} task is left to claim.${left.length > 0 ? ` Their claim ran out, so take them only by number: ${names}.` : ""}${ended.length > 0 ? ` Their block ended, so take them only by number: ${endedNames}.` : ""} Ask to be woken with zboard_tasks({"kind":"${kind}","wake":true}).`,
      }
    }
  }
  if (!got) throw new Error(`#${wanted} could not be claimed. Read it with zboard_read.`)
  const id = got.task.id
  await rememberLease(context, entry, id, started)
  addPending(session, got.task, context.now())
  await context.save()
  const warning = await relabel(context, me, id)
  const thread = await context.thread(me, id, { limit: 10 }).catch((error) => `The thread could not be read: ${errorMessage(error)}`)
  const stuck = assistant ? "Stuck: action fail, with a note." : "Stuck: action block or fail, with a note."
  return {
    id,
    content: `You hold task #${id} until ${when(got.claim.until)}.${warning} Renew it with zboard_task({"action":"renew","id":"${id}"}) while you work. When done: zboard_task({"action":"complete","id":"${id}","note":"what came of it"}). ${stuck}\n\n${thread}`,
  }
}

/**
 * A claim on `id` that this session's subagent holds becomes this session's, so
 * that it can end it. `name` is what the task is labelled with; `giveBack`
 * returns the claim when that did not work out.
 */
async function adopt(context: ToolContext, sessionID: string, entry: SessionState, id: string) {
  const { watcher, front, save } = context
  if (entry.claims.some((claim) => claim.task === id)) return undefined
  const descends = (other: string): boolean => {
    for (let parent = front.sessions[other]?.parent; parent; parent = front.sessions[parent]?.parent)
      if (parent === sessionID) return true
    return false
  }
  const without = <T extends { task: string }>(claims: T[]): T[] => claims.filter((claim) => claim.task !== id)
  for (const [other, session] of Object.entries(front.sessions)) {
    if (!descends(other)) continue
    const held = [watcher.sessions[other]?.claims ?? [], session.stash].flat().find((claim) => claim.task === id)
    if (!held) continue
    const child = watcher.sessions[other]
    if (child) child.claims = without(child.claims)
    session.stash = without(session.stash)
    entry.claims.push(held)
    await watcher.save()
    await save()
    const giveBack = async (): Promise<void> => {
      // As it is now: a refused claim is kept as lapsed.
      const claim = entry.claims.find((one) => one.task === id) ?? held
      entry.claims = without(entry.claims)
      const back = watcher.sessions[other]
      if (back) back.claims = [...without(back.claims), claim]
      else session.stash = [...without(session.stash), claim]
      await watcher.save()
      await save()
    }
    return { name: session.name, giveBack }
  }
  return undefined
}

/** Runs an action on a claim that may be a subagent's. */
async function forSubagent(
  context: ToolContext,
  sessionID: string,
  entry: SessionState,
  id: string,
  action: (child: string | undefined) => Promise<string>,
): Promise<string> {
  const taken = await adopt(context, sessionID, entry, id)
  try {
    return await action(taken?.name)
  } catch (error) {
    await taken?.giveBack()
    throw error
  }
}

async function release(
  context: ToolContext,
  sessionID: string,
  entry: SessionState,
  id: string,
  note: string,
  child?: string,
): Promise<string> {
  const { watcher, hooks } = context
  const me = entry.name
  const off = [releasedChange(me), ...(child ? [releasedChange(child)] : [])]
  if (entry.claims.some((claim) => claim.task === id)) {
    hooks.released.delete(id)
    const told = await watcher.tasks(entry).release(id, note)
    const late = hooks.released.delete(id)
    await endTie(context, sessionID, id)
    const warning = await relabel(context, me, id, ...off)
    if (!late) return `Released #${id}; it is ready for others.${waiting(id, told)}${warning}`
    const now = await readTask(watcher.client, me, id)
    const holder = holderOf(now)
    return `Your claim on #${id} had already run out; your note is posted.${holder ? ` ${holder} holds it now.` : ""}${waiting(id, told)}${warning}`
  }
  // By anybody, once a claim ran out: the name comes off and the note is posted.
  const task = await readTask(watcher.client, me, id)
  if (!ranOut(task)) {
    const holder = holderOf(task)
    throw new Error(
      holder
        ? `${holder} holds #${id}, so only that claim can release it. Wait until it ends.`
        : `Nothing to release: #${id} is ${task.task?.state} and no claim on it was left open.`,
    )
  }
  await endTie(context, sessionID, id)
  const warning = await relabel(context, me, id, releasedChange(label(task, "claimed-by")!))
  const { message } = await postMessage(watcher.client, me, { re: id }, `Released. ${note}`, [task.task!.by].filter((actor) => nameOf(actor) !== me))
  return `Released #${message.re}: ${claimedBy(task)}'s claim had run out. It is ready for others.${warning}`
}

/** Releases a claim without posting a note; the caller posts it. */
export async function releaseOnly(
  context: { watcher: Watcher; hooks: ClaimHooks },
  entry: SessionState,
  id: string,
): Promise<{ task: Message }> {
  const { watcher, hooks } = context
  const claim = entry.claims.find((one) => one.task === id)
  if (!claim) throw new Error(`You do not hold #${id}.`)
  const drop = async (): Promise<void> => {
    entry.claims = entry.claims.filter((one) => one.task !== id)
    await watcher.save()
  }
  try {
    const { task } = await watcher.client.post<{ task: Message }>(entry.name, `/tasks/${id}/release`, {
      epoch: claim.epoch,
      token: claim.token,
    })
    await drop()
    return { task }
  } catch (error) {
    if (!(error instanceof BoardError && error.code === "claim_lost")) throw error
    await drop()
    hooks.released.add(id)
    return { task: await readTask(watcher.client, entry.name, id) }
  }
}

/** The board takes 10,000 characters per message; mentions and the heading need room too. */
const PART = 9_000

/** Posts a result that came too late, in as many replies as it takes. Returns the first one's number. */
async function postLate(client: BoardClient, me: string, id: string, note: string): Promise<string> {
  const parts: string[] = []
  for (let at = 0; at < note.length; ) {
    let end = Math.min(at + PART, note.length)
    // Not between the two halves of one character.
    if (end < note.length && /[\uD800-\uDBFF]/.test(note.charAt(end - 1))) end--
    parts.push(note.slice(at, end))
    at = end
  }
  const { by } = (await readTask(client, me, id)).task!
  let first = ""
  for (const [index, part] of parts.entries()) {
    const heading = parts.length > 1 ? ` (${index + 1} of ${parts.length})` : ""
    const text = `Late result${heading}, the task is not changed. ${part}`
    const { message } = await postMessage(client, me, { re: id }, text, [by])
    first ||= message.id
  }
  return first
}

/** complete, fail and block, with the late finish: the result is kept even when the task moved on. */
async function finish(
  context: ToolContext,
  sessionID: string,
  entry: SessionState,
  id: string,
  action: "complete" | "fail" | "block",
  note: string,
  child?: string,
  hours?: number,
): Promise<string> {
  const { watcher, now } = context
  const me = entry.name
  const tasks = watcher.tasks(entry)
  const held = entry.claims.find((claim) => claim.task === id)
  let told: Told
  try {
    told = await tasks[action](id, note)
  } catch (error) {
    let failed = error
    if (error instanceof ClaimOver) {
      try {
        const posted = await postLate(watcher.client, me, id, note)
        return `${error.message} Nothing on the task was changed; your note is posted as reply #${posted}. Do not redo the work.`
      } catch (again) {
        failed = again
      }
    }
    // lib dropped a claim the board refused. Without it the same call could not be made again.
    if (!held || entry.claims.some((claim) => claim.task === id)) throw failed
    entry.claims.push({ ...held, until: new Date(now()).toISOString(), lapsed: true })
    await watcher.save()
    throw new Error(
      `Your claim on #${id} is over and your note is not saved yet: ${explain(failed)} Do not redo the work. Make the same call again to save it.`,
    )
  }
  let until: string | undefined
  let endFailed = ""
  if (action === "block") {
    try {
      until = await setBlockEnd(context, me, id, hours)
    } catch (error) {
      endFailed = ` Warning: the block's end was not set (${errorMessage(error)}); the block itself counts.`
    }
  }
  await endTie(context, sessionID, id)
  const off = [unclaimedChange(me), ...(child ? [unclaimedChange(child)] : [])]
  const blockChange: Change = {
    set: {
      "blocked-by": me,
      ...(until ? { "block-until": until } : {}),
      ...(until && hours !== undefined
        ? { "blocked-at": new Date(Date.parse(until) - hours * 3_600_000).toISOString() }
        : {}),
    },
    unset: ["block-ended"],
  }
  const warning = await relabel(
    context,
    me,
    id,
    ...off,
    action === "block" ? blockChange : endedChange(me, now()),
  )
  const said = action === "complete" ? "Completed" : action === "fail" ? "Failed" : "Blocked"
  const after =
    action === "block"
      ? until
        ? ` It runs until ${when(until)}; renew extends it, or unblock it early.`
        : " Once the reason is gone, unblock it and claim it again."
      : ""
  return `${said} #${id}.${after}${waiting(id, told)}${endFailed}${warning}`
}

/** Extends a block, and shows the new end in the task's thread. */
async function extendBlock(
  context: ToolContext,
  entry: SessionState,
  id: string,
  hours: number | undefined,
  note: string | undefined,
  assistant = false,
): Promise<string> {
  const me = entry.name
  const until = await setBlockEnd(context, me, id, hours)
  if (!until) {
    // An old server has no block end: renewing a task not held says so, as today.
    await context.watcher.tasks(entry).renew(id, (await context.times()).claimMinutes * 60)
    throw new Error(`The board did not set an end for #${id}.`)
  }
  const warning = await relabel(context, me, id, {
    set: {
      "block-until": until,
      ...(hours !== undefined
        ? { "blocked-at": new Date(Date.parse(until) - hours * 3_600_000).toISOString() }
        : {}),
    },
  })
  let reply = ""
  try {
    const text = `Block extended until ${when(until)}.${note ? ` ${assistant ? unmention(note) : note}` : ""}`
    await postMessage(context.watcher.client, me, { re: id }, text)
  } catch (error) {
    reply = ` But the reply that shows the extension was not posted (${errorMessage(error)}): post it yourself with zboard_post({"reply_to":"${id}","text":"..."}).`
  }
  return `Block on #${id} now runs until ${when(until)}.${reply}${warning}`
}

export async function act(
  context: ToolContext,
  sessionID: string,
  session: FrontSession,
  entry: SessionState,
  action: string,
  input: Input,
): Promise<{ id: string; content: string }> {
  const { watcher, now } = context
  const me = entry.name
  const tasks = watcher.tasks(entry)
  const assistant = isReviewAssistant(session)
  const id = messageID(input.id)
  const done = (content: string) => ({ id, content })

  if (action === "renew") {
    const times = await context.times()
    const hours = hoursOf(input)
    const note = optional(input.note)
    if (!entry.claims.some((claim) => claim.task === id)) {
      const task = await readTask(watcher.client, me, id)
      if (task.task?.state === "blocked") {
        if (blockedKind(task) === "edited")
          throw new Error(
            `#${id} is held by the board because its text was edited: that hold does not expire and cannot be extended.`,
          )
        return done(await extendBlock(context, entry, id, hours, note, assistant))
      }
    }
    const started = context.now()
    const { until } = await withClaimLock(context.front, id, () => tasks.renew(id, leaseOf(input, times)))
    await rememberLease(context, entry, id, started)
    const warning = await relabel(context, me, id, ...(note ? [{ set: { progress: progressLabel(note) } }] : []))
    return done(`You hold task #${id} until ${when(until)}.${warning}`)
  }
  if (action === "release") {
    const note = required(input, "note", "where you stopped, for whoever takes it next")
    const body = assistant ? unmention(note) : note
    return done(
      await withClaimLock(context.front, id, () =>
        forSubagent(context, sessionID, entry, id, (child) => release(context, sessionID, entry, id, body, child)),
      ),
    )
  }
  if (action === "complete" || action === "fail" || action === "block") {
    const why = { complete: "what came of the task", fail: "why it cannot be done", block: "what it waits for" }[action]
    const hours = action === "block" ? hoursOf(input) : undefined
    const note = required(input, "note", why)
    const body = assistant ? unmention(note) : note
    return done(
      await withClaimLock(context.front, id, () =>
        forSubagent(context, sessionID, entry, id, (child) => finish(context, sessionID, entry, id, action, body, child, hours)),
      ),
    )
  }
  if (action === "unblock" || action === "reopen") {
    const state = (await readTask(watcher.client, me, id)).task?.state
    if (action === "unblock" && state !== "blocked") throw new Error(`#${id} is ${state}, not blocked. There is nothing to unblock.`)
    if (action === "reopen" && state !== "failed")
      throw new Error(`#${id} is ${state}. The board reopens only failed tasks; to do ended work again, create it with round: 2.`)
    const told = await tasks.resume(id, action, optional(input.note))
    return done(`${action === "unblock" ? "Unblocked" : "Reopened"} #${id}, now ${told.state}.${waiting(id, told)}`)
  }
  if (action === "assign") {
    const name = optional(input.for) ? plainName(input.for) : undefined
    const told = await tasks.assign(id, name ? actorOf(name) : undefined, optional(input.note))
    return done(name ? `Assigned #${id} to ${name}, who is told.` : `Anyone can claim #${id} now.${waiting(id, told)}`)
  }
  if (action === "cancel") {
    const note = required(input, "note", "why it is not needed")
    const task = await readTask(watcher.client, me, id)
    const told = await withClaimLock(context.front, id, () => tasks.cancel(id, note))
    await endTie(context, sessionID, id)
    const holder = label(task, "claimed-by")
    const warning = await relabel(context, me, id, ...(holder ? [unclaimedChange(holder)] : []), endedChange(me, now()))
    return done(
      `Canceled #${id}. A task that needs it now waits for ever: cancel that one too, or finish parts as "dropped" instead.${waiting(id, told)}${warning}`,
    )
  }
  throw new Error(
    `action must be one of create, claim, renew, release, complete, fail, block, unblock, reopen, assign, cancel. ${fence(action)}`,
  )
}

/** The actions a subagent may take on the task its parent claimed for it. */
export async function childAct(
  context: ToolContext,
  sessionID: string,
  session: FrontSession,
  entry: SessionState,
  tie: { tie: Tie; parentEntry: SessionState; claim: SessionState["claims"][number] } | undefined,
  action: string,
  input: Input,
): Promise<{ id: string; content: string }> {
  const { watcher } = context
  if (!tie) throw new Error("You have no task from your parent. Ask your parent for a task.")
  if (action === "request") {
    const note = required(input, "note", "what you need next")
    if (!tie.tie.program)
      throw new Error(`#${tie.tie.task} has no program, so you can hold only this task. Ask your parent when it is done.`)
    const text = [
      `Your subagent ${session.name} (session ${sessionID}) holds #${tie.tie.task} and asks for another task of ${tie.tie.program}.`,
      `Finish #${tie.tie.task} (complete or fail), claim the next task of ${tie.tie.program}, then resume the subagent with sessionID ${sessionID}.`,
      `It says: ${note}`,
    ].join("\n")
    const resume = !watcher.isBusy(tie.tie.parent)
    await context.synthetic({
      sessionID: tie.tie.parent,
      description: `Subagent ${session.name} asks for another task`,
      text,
      metadata: { source: SOURCE, kind: "request", threadID: tie.tie.task },
      resume,
      delivery: "steer",
    })
    if (resume) {
      const parent = context.front.sessions[tie.tie.parent]
      if (parent) {
        parent.wakes += 1
        await context.save()
      }
    }
    return {
      id: "",
      content: `Asked your parent for another task of ${tie.tie.program}. Keep working on #${tie.tie.task} until it hands you one.`,
    }
  }
  const id = messageID(input.id)
  const done = (content: string) => ({ id, content })
  if (action === "renew") {
    if (id !== tie.tie.task) throw new Error(`You hold only #${tie.tie.task}, not #${id}.`)
    const note = required(input, "note", "what you have done so far")
    const times = await context.times()
    const started = context.now()
    const { until } = await withClaimLock(context.front, id, () =>
      watcher.tasks(tie.parentEntry).renew(id, leaseOf(input, times)),
    )
    await rememberLease(context, tie.parentEntry, id, started)
    const warning = await relabel(context, tie.parentEntry.name, id, { set: { progress: progressLabel(note) } })
    return done(`You hold task #${id} until ${when(until)}.${warning}`)
  }
  if (action === "release") {
    if (id !== tie.tie.task) throw new Error(`You hold only #${tie.tie.task}, not #${id}.`)
    const note = required(input, "note", "where you stopped, for whoever takes it next")
    const parentName = tie.parentEntry.name
    const { task } = await withClaimLock(context.front, id, () => releaseOnly(context, tie.parentEntry, id))
    const warning = await relabel(context, parentName, id, releasedChange(parentName))
    const mentions = [task.task?.assignedBy?.actor, task.task?.by].filter(
      (actor): actor is string => !!actor && nameOf(actor) !== session.name,
    )
    let told: Told
    try {
      await postMessage(watcher.client, session.name, { re: id }, `Released. ${note}`, mentions)
      told = { told: mentions.map(nameOf) }
    } catch (error) {
      told = { told: [], failed: errorMessage(error) }
    }
    await endTie(context, tie.tie.parent, id)
    return done(`Released #${id}; it is ready for others.${waiting(id, told)}${warning}`)
  }
  throw new Error(`A subagent may only renew or release its task, or request another from its parent. ${fence(action)}`)
}
