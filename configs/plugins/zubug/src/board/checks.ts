// What the plugin looks at in each round of lib's watcher: claims about to end,
// left tasks, waited-for kinds, held notices, and who need not be watched.
import { randomUUID } from "node:crypto"
import { errorMessage, nameOf, type Message } from "../../lib/board.js"
import type { SessionState } from "../../lib/state.js"
import type { MoreNotice, Watcher } from "../../lib/watcher.js"
import type { CampaignLabel } from "./board.js"
import type { Programs } from "./program.js"
import { pausedNames, type Front, type FrontSession, type Snapshot } from "./front.js"
import {
  assistantClaimEnding,
  blockEnding,
  childClaimEnding,
  fence,
  IDLE_BEFORE_LEAVE_MS,
  pausedClaimEnding,
  UNTRUSTED,
  wording,
} from "./settings.js"
import { blockEnded, blockedKind, claimedBy, epochOf, isCoordinator, isOperatorAsk, isReviewAssistant, label, listTasks, ranOut, takeable, titleLine } from "./tasks.js"
import type { BoardTimes } from "./times.js"
import { endTie, isTied, prunePending, withClaimLock } from "./ties.js"

export interface CheckContext {
  front: Front
  save: () => Promise<void>
  watcher: () => Watcher
  now: () => number
  times: () => Promise<BoardTimes>
  machine: string
  /** Whether a notice of this session would reach a paused agent. */
  paused: (sessionID: string) => Promise<boolean>
  deliver: (sessionID: string, held: FrontSession["held"][number]) => Promise<void>
  log: (error: unknown) => void
  programs: Programs
  /** Set on a machine that takes campaign work. */
  campaignLabel?: CampaignLabel
  /** Whether a campaign session's machine has a free subagent slot. */
  hasSlot?: (sessionID: string) => Promise<boolean>
  /** Whether a session is waiting for an operator answer (campaign requests). */
  isWaiting?: (sessionID: string) => Promise<boolean>
  /** Saves which agent the session is. */
  identify: (sessionID: string, session: FrontSession) => Promise<void>
  /** Tells the doorbell that the set of sessions changed. */
  sessionsChanged?: () => void
}

// Once per round for the whole process, not once per session.
function snapshot({ front, watcher, now }: CheckContext, sessionID: string, as: string): Promise<Snapshot> {
  if (!front.snapshot || front.served.has(sessionID)) {
    front.served.clear()
    const at = now()
    front.snapshot = listTasks(watcher().client, as, undefined).then((tasks) => {
      front.lastTasks = tasks
      // Only tasks still left stay suspects.
      const left = new Set(tasks.filter(ranOut).map(leftKey))
      for (const key of front.suspects) if (!left.has(key)) front.suspects.delete(key)
      return { at, tasks }
    })
    front.snapshot.catch(() => (front.snapshot = undefined))
  }
  front.served.add(sessionID)
  return front.snapshot
}

const leftKey = (task: Message): string => `left:${task.id}:${label(task, "claimed-at")}`

function claimWarnings({ front, watcher, now }: CheckContext, sessionID: string, entry: SessionState, times: BoardTimes): MoreNotice[] {
  const session = front.sessions[sessionID]!
  const paused = pausedNames().has(session.name)
  const warnBefore = times.claimWarnMinutes * 60_000
  const warnings: MoreNotice[] = []
  for (const claim of entry.claims) {
    if (isTied(front, sessionID, claim.task)) continue
    const left = Date.parse(claim.until) - now()
    if (claim.lapsed || left <= 0 || left >= Math.min(warnBefore, (claim.lease * 1000) / 3)) continue
    // A renewal changes `until`, so the new end is warned again.
    const key = `ending:${claim.task}:${claim.epoch}:${claim.until}`
    const said = paused
      ? pausedClaimEnding(claim)
      : isReviewAssistant(session)
        ? assistantClaimEnding(claim)
        : wording.claimEnding(claim)
    warnings.push({ key, ...said, metadata: { threadID: claim.task, warning: true } })
  }
  if (session.claim) {
    const parentEntry = watcher().sessions[session.claim.parent]
    const claim = parentEntry?.claims.find((one) => one.task === session.claim!.task)
    if (claim && !claim.lapsed) {
      const left = Date.parse(claim.until) - now()
      if (left > 0 && left < Math.min(warnBefore, (claim.lease * 1000) / 3)) {
        const key = `ending:${claim.task}:${claim.epoch}:${claim.until}`
        warnings.push({ key, ...childClaimEnding(claim), metadata: { threadID: claim.task, warning: true } })
      }
    }
  }
  return warnings
}

/** Renews a tied claim only while the child is running or waiting for an operator answer. */
async function renewTiedClaim(
  context: CheckContext,
  sessionID: string,
  session: FrontSession,
  times: BoardTimes,
): Promise<void> {
  const tie = session.claim
  if (!tie) return
  const { front, watcher, now, log } = context
  const parentEntry = watcher().sessions[tie.parent]
  if (!parentEntry) return
  const claim = parentEntry.claims.find((one) => one.task === tie.task)
  if (!claim || claim.lapsed) return
  const left = Date.parse(claim.until) - now()
  if (left <= 0) return
  const waiting = await context.isWaiting?.(sessionID).catch(() => false)
  if (!watcher().isBusy(sessionID) && !waiting) return
  if (left >= (claim.lease * 1000) / 2) return
  try {
    await withClaimLock(front, tie.task, () => watcher().tasks(parentEntry).renew(tie.task, claim.lease))
  } catch (error) {
    log(new Error(`tied claim renew failed: ${errorMessage(error)}`))
  }
}

/** A block about to end, for the session that blocked it (or the creator, if the web did). */
function blockWarnings(
  { front, now }: CheckContext,
  session: FrontSession,
  tasks: Message[],
  times: BoardTimes,
): MoreNotice[] {
  const paused = pausedNames().has(session.name)
  return tasks.flatMap((task) => {
    if (task.task?.state !== "blocked" || blockedKind(task) === "edited") return []
    const until = label(task, "block-until")
    const end = Date.parse(until ?? "")
    if (!until || !Number.isFinite(end)) return []
    const blocker = label(task, "blocked-by")
    const owner = blocker !== undefined && /^[\w.-]{1,64}$/.test(blocker) ? blocker : nameOf(task.task!.by)
    if (owner !== session.name) return []
    const left = end - now()
    if (left <= 0) return []
    const started = Date.parse(label(task, "blocked-at") ?? "")
    const length = Number.isFinite(started) && started <= end ? end - started : times.blockDays * 86_400_000
    // Never earlier than the last third of the block.
    const lead = Math.min(times.blockWarnHours * 3_600_000, length / 3)
    if (left >= lead) return []
    return [
      {
        key: `block-ending:${task.id}:${until}`,
        ...blockEnding(task.id, until, paused),
        metadata: { threadID: task.id, warning: true },
      },
    ]
  })
}

function leftTasks({ front }: CheckContext, session: FrontSession, tasks: Message[]): MoreNotice[] {
  const coordinator = isCoordinator(session)
  return tasks.flatMap((task) => {
    if (!ranOut(task) || nameOf(task.task!.by) !== session.name || label(task, "claimed-by") === session.name) return []
    const holder = claimedBy(task)
    const key = leftKey(task)
    if (!front.suspects.has(key)) {
      front.suspects.add(key)
      return []
    }
    return [
      {
        key,
        description: `The claim on #${task.id} ran out`,
        text: [
          `A task you created was left: ${holder}'s claim ran out.`,
          fence(`#${task.id}: ${titleLine(task)}`),
          coordinator
            ? `Release it (zboard_task action release with a note), or do nothing if ${holder} is still working.`
            : `Nobody gets it unasked. Release it (zboard_task action release with a note), claim it by number, or do nothing if ${holder} is still working.`,
          UNTRUSTED,
        ].join("\n"),
        metadata: { threadID: task.id },
      },
    ]
  })
}

/** The ready tasks a waiting session is meant to hear about, as `<id>:<epoch>` keys. */
export function waitedFor(session: FrontSession, tasks: Message[], machine: string): Array<{ key: string; task: Message }> {
  return tasks
    .filter((task) =>
      session.waits.some(
        (wait) => label(task, "kind") === wait.kind && (wait.hunt === undefined || label(task, "hunt") === wait.hunt),
      ),
    )
    .filter((task) => !isReviewAssistant(session) || isOperatorAsk(task))
    .filter((task) => takeable(task, session.name, machine))
    .map((task) => ({ key: `${task.id}:${epochOf(task)}`, task }))
}

async function kindNotices(context: CheckContext, session: FrontSession, tasks: Message[]): Promise<MoreNotice[]> {
  if (session.waits.length === 0) return []
  const ready = waitedFor(session, tasks, context.machine)
  const fresh = ready.filter(({ key }) => !session.announced.includes(key))
  const announced = ready.map(({ key }) => key)
  if (announced.join() !== session.announced.join()) {
    session.announced = announced
    await context.save()
  }
  if (fresh.length === 0) return []
  const ask = isReviewAssistant(session) && fresh.every(({ task }) => isOperatorAsk(task))
  return [
    {
      // `announced` decides what is news: a task blocked and unblocked keeps its epoch.
      key: `kind:${randomUUID()}`,
      description: `${fresh.length} new ready task${fresh.length === 1 ? "" : "s"}`,
      text: [
        "New ready tasks of a kind you asked for:",
        fence(fresh.map(({ task }) => `#${task.id} ${label(task, "hunt")} ${label(task, "kind")}: ${titleLine(task)}`).join("\n")),
        `Take one with zboard_task({"action":"claim","id":"<number>"}).`,
        UNTRUSTED,
      ].join("\n"),
      metadata: ask ? { ask: true } : {},
    },
  ]
}

const holdsNothing = (session: FrontSession, entry: SessionState, tasks: Message[]): boolean =>
  session.claim === undefined &&
  entry.claims.every((claim) => claim.lapsed) &&
  session.waits.length === 0 &&
  session.held.length === 0 &&
  !tasks.some(
    (task) =>
      nameOf(task.task!.by) === session.name ||
      (task.task!.for !== null && nameOf(task.task!.for) === session.name) ||
      // A block this session set stays watched until it ends, so its warning can wake it.
      (task.task!.state === "blocked" &&
        blockedKind(task) !== "edited" &&
        label(task, "blocked-by") === session.name &&
        Number.isFinite(Date.parse(label(task, "block-until") ?? ""))),
  )

/** True when the session left the watcher. */
async function leaveIfIdle(context: CheckContext, sessionID: string, entry: SessionState, taken: Snapshot): Promise<boolean> {
  const { front, watcher, now } = context
  const session = front.sessions[sessionID]!
  const stopped =
    !watcher().isBusy(sessionID) && (session.parent !== undefined || now() - session.lastRun >= IDLE_BEFORE_LEAVE_MS)
  // A list read before the session last acted may miss what it did.
  if (!stopped || taken.at <= session.lastRun || !holdsNothing(session, entry, taken.tasks)) {
    front.idle.delete(sessionID)
    return false
  }
  // Two rounds, so that the inbox is read once more after the last task ended.
  const rounds = (front.idle.get(sessionID) ?? 0) + 1
  front.idle.set(sessionID, rounds)
  if (rounds < 2) return false
  front.idle.delete(sessionID)
  session.stash = entry.claims
  await context.save()
  await watcher().leave(sessionID)
  context.sessionsChanged?.()
  return true
}

const hasTieOrPending = (front: Front, parentID: string, task: string): boolean =>
  (front.sessions[parentID]?.pendingClaims?.some((one) => one.task === task) ?? false) ||
  Object.values(front.sessions).some((one) => one.claim?.parent === parentID && one.claim.task === task)

/** A campaign session hears of its campaign's tasks only. */
async function claimableBy(
  context: CheckContext,
  sessionID: string,
  tasks: Message[],
): Promise<{ campaign: boolean; tasks: Message[] }> {
  const wanted = await context.campaignLabel?.(sessionID)
  if (!wanted) return { campaign: false, tasks }
  return {
    campaign: true,
    tasks: wanted.key === "" ? [] : tasks.filter((task) => label(task, wanted.key) === wanted.value),
  }
}

export async function moreNotices(context: CheckContext, sessionID: string, entry: SessionState): Promise<MoreNotice[]> {
  const { front, save, watcher, log } = context
  context.sessionsChanged?.()
  const session = front.sessions[sessionID]
  if (!session) return []
  if (watcher().isBusy(sessionID)) session.lastRun = context.now()
  if (session.held.length > 0 && !(await context.paused(sessionID))) {
    const held = session.held.splice(0)
    await save()
    for (const notice of held) await context.deliver(sessionID, notice).catch(log)
  }
  prunePending(front, sessionID, entry, context.now())
  for (const claim of entry.claims) {
    if (!claim.lapsed) continue
    if (hasTieOrPending(front, sessionID, claim.task))
      await endTie({ front, watcher: watcher(), save, now: context.now }, sessionID, claim.task)
  }
  const times = await context.times()
  await renewTiedClaim(context, sessionID, session, times)
  const warnings = claimWarnings(context, sessionID, entry, times)
  try {
    const taken = await snapshot(context, sessionID, session.name)
    const claimable = await claimableBy(context, sessionID, taken.tasks)
    // A campaign session with no free slot is not woken for tasks. Leaving
    // `announced` untouched means tasks still ready are named once a slot frees.
    const slotFree =
      !claimable.campaign ||
      session.waits.length === 0 ||
      (await context.hasSlot?.(sessionID).catch(() => true)) !== false
    const notices = [
      ...warnings,
      ...blockWarnings(context, session, taken.tasks, times),
      ...leftTasks(context, session, taken.tasks),
      ...(slotFree ? await kindNotices(context, session, claimable.tasks) : []),
    ]
    // A failure here must not drop the others: `announced` already names them.
    try {
      if (session.agent === undefined) await context.identify(sessionID, session)
      notices.push(
        ...(await context.programs.notices(session, entry, taken.tasks, {
          stopped: session.parent !== undefined && !watcher().isBusy(sessionID),
          paused: () => context.paused(sessionID),
        })),
      )
    } catch (error) {
      log(new Error(`program channel: ${errorMessage(error)}`))
    }
    if (notices.length === 0 && (await leaveIfIdle(context, sessionID, entry, taken))) return []
    return notices
  } catch (error) {
    log(new Error(`board check failed: ${errorMessage(error)}`))
    return warnings
  }
}
