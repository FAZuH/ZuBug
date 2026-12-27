// Claims a parent holds for a subagent: the pending claim, the tie to the
// child, and the in-memory locks and waiters around them.
import { asRecord } from "../json.js"
import type { Claim, SessionState } from "../../lib/state.js"
import type { Watcher } from "../../lib/watcher.js"
import type { Front, FrontSession } from "./front.js"

export interface PendingClaim {
  task: string
  program?: string
  at: number
}

export interface Tie {
  task: string
  parent: string
  program?: string
  since: number
}

export interface TieContext {
  front: Front
  watcher: Watcher
  save: () => Promise<void>
  now: () => number
}

export const pendingOf = (session: FrontSession): PendingClaim[] => (session.pendingClaims ??= [])

export function addPending(session: FrontSession, task: { id: string; labels?: Record<string, string> }, now: number): void {
  const program = task.labels?.program
  const list = pendingOf(session).filter((one) => one.task !== task.id)
  list.push({ task: task.id, ...(program ? { program } : {}), at: now })
  session.pendingClaims = list
}

export function removePending(session: FrontSession, task: string): void {
  if (!session.pendingClaims) return
  session.pendingClaims = session.pendingClaims.filter((one) => one.task !== task)
}

/** Drops pending claims whose claim is gone, lapsed or past its lease. */
export function prunePending(front: Front, sessionID: string, entry: SessionState, now: number): boolean {
  const session = front.sessions[sessionID]
  if (!session?.pendingClaims?.length) return false
  const before = session.pendingClaims.length
  session.pendingClaims = session.pendingClaims.filter((pending) => {
    const claim = entry.claims.find((one) => one.task === pending.task)
    return claim !== undefined && !claim.lapsed && Date.parse(claim.until) > now
  })
  return session.pendingClaims.length !== before
}

const taskNumbers = (input: unknown): string[] => {
  const prompt = asRecord(input)?.prompt
  if (typeof prompt !== "string") return []
  return [...prompt.matchAll(/#(\d+)/g)].map((match) => match[1]!)
}

const reservedByOther = (front: Front, task: string, callID: string): boolean =>
  [...front.reservations.entries()].some(([id, one]) => id !== callID && one === task)

/** The pending claim a subagent call's prompt names, without reserving it. */
export function matchPending(front: Front, sessionID: string, input: unknown, callID: string): PendingClaim | undefined {
  const session = front.sessions[sessionID]
  if (!session) return undefined
  const existing = front.reservations.get(callID)
  if (existing !== undefined) {
    const pending = session.pendingClaims?.find((one) => one.task === existing)
    if (pending) return pending
    front.reservations.delete(callID)
  }
  const numbers = new Set(taskNumbers(input))
  if (numbers.size === 0) return undefined
  const candidates = (session.pendingClaims ?? [])
    .filter((one) => numbers.has(one.task) && !reservedByOther(front, one.task, callID))
    .sort((a, b) => a.at - b.at || Number(a.task) - Number(b.task))
  return candidates[0]
}

/** Reserves the oldest pending claim whose task number appears as `#N` in the prompt. */
export function reservePending(front: Front, sessionID: string, input: unknown, callID: string): PendingClaim | undefined {
  const chosen = matchPending(front, sessionID, input, callID)
  if (!chosen) return undefined
  const target = asRecord(input)?.sessionID
  if (typeof target === "string" && target) {
    const child = front.sessions[target]
    if (child) {
      const program = chosen.program ?? null
      if (child.tiedProgram !== undefined && child.tiedProgram !== program)
        throw new Error(
          `This subagent already holds a task of ${child.tiedProgram ?? "no program"}; start a new subagent for another program.`,
        )
      if (child.claim && child.claim.task !== chosen.task)
        throw new Error(
          `This subagent still holds #${child.claim.task}; complete or release it before handing it #${chosen.task}.`,
        )
    }
  }
  front.reservations.set(callID, chosen.task)
  return chosen
}

export const releaseReservation = (front: Front, callID: string): void => void front.reservations.delete(callID)

export const reservedByOtherCall = (front: Front, task: string, callID: string): boolean =>
  reservedByOther(front, task, callID)

export function waitForTie(front: Front, childID: string, ms: number): Promise<void> {
  return new Promise((resolve) => {
    const waiters = front.tieWaiters.get(childID) ?? new Set<() => void>()
    front.tieWaiters.set(childID, waiters)
    let done = false
    const finish = (): void => {
      if (done) return
      done = true
      clearTimeout(timer)
      waiters.delete(finish)
      if (waiters.size === 0) front.tieWaiters.delete(childID)
      resolve()
    }
    const timer = setTimeout(finish, ms)
    waiters.add(finish)
  })
}

export function wakeTie(front: Front, childID: string): void {
  const waiters = front.tieWaiters.get(childID)
  if (!waiters) return
  for (const wake of [...waiters]) wake()
}

export function withClaimLock<T>(front: Front, task: string, run: () => Promise<T>): Promise<T> {
  const previous = front.claimLocks.get(task) ?? Promise.resolve()
  const next = previous.then(run, run)
  front.claimLocks.set(task, next.catch(() => undefined))
  return next
}

/** Whether a parent's claim on `task` is tied to a child. */
export const isTied = (front: Front, parentID: string, task: string): boolean =>
  Object.values(front.sessions).some((one) => one.claim?.parent === parentID && one.claim.task === task)

export const tieOf = (front: Front, childID: string): Tie | undefined => front.sessions[childID]?.claim

/** Ends a child's tie: stops following the task thread and forgets the claim. */
export async function clearTie(
  context: TieContext,
  sessionID: string,
  session: FrontSession,
  tie: Tie,
): Promise<void> {
  if (session.tieFollow) {
    await context.watcher.client.unfollow(session.name, { thread: session.tieFollow }).catch(() => undefined)
    delete session.tieFollow
  }
  if (session.claim?.task === tie.task && session.claim.parent === tie.parent) delete session.claim
  await context.save()
}

/** Ends every tie a parent has on `task`, and drops its pending claim. */
export async function endTie(context: TieContext, parentID: string, task: string): Promise<void> {
  const parent = context.front.sessions[parentID]
  if (parent) removePending(parent, task)
  for (const [childID, child] of Object.entries(context.front.sessions)) {
    if (child.claim?.parent !== parentID || child.claim.task !== task) continue
    await clearTie(context, childID, child, child.claim)
  }
  await context.save()
}

/** Ties a child to the pending claim its parent reserved for it. Idempotent. */
export async function storeTie(
  context: TieContext,
  childID: string,
  parentID: string,
  pending: PendingClaim,
): Promise<FrontSession | undefined> {
  const child = context.front.sessions[childID]
  const parent = context.front.sessions[parentID]
  if (!child || !parent) return undefined
  if (child.claim) {
    if (child.claim.task === pending.task && child.claim.parent === parentID) return child
    return undefined
  }
  child.claim = {
    task: pending.task,
    parent: parentID,
    ...(pending.program ? { program: pending.program } : {}),
    since: context.now(),
  }
  child.tiedProgram = pending.program ?? null
  child.tieChecked = true
  child.ended = false
  removePending(parent, pending.task)
  await context.watcher.client.post(child.name, "/me/inbox/follow", { thread: pending.task }).catch(() => undefined)
  child.tieFollow = pending.task
  await context.save()
  wakeTie(context.front, childID)
  return child
}

/** The active tie of a child, revalidated against its parent's saved claim. */
export async function ensureTie(
  context: TieContext,
  sessionID: string,
  session: FrontSession,
): Promise<{ tie: Tie; parentEntry: SessionState; claim: Claim } | undefined> {
  if (session.parent === undefined) return undefined
  const active = async (): Promise<{ tie: Tie; parentEntry: SessionState; claim: Claim } | undefined> => {
    const tie = session.claim
    if (!tie) return undefined
    const parentEntry = context.watcher.sessions[tie.parent]
    const claim = parentEntry?.claims.find((one) => one.task === tie.task)
    if (!parentEntry || !claim || claim.lapsed || Date.parse(claim.until) <= context.now()) {
      await clearTie(context, sessionID, session, tie)
      return undefined
    }
    return { tie, parentEntry, claim }
  }
  const found = await active()
  if (found) return found
  if (session.claim === undefined && !session.tieChecked) {
    session.tieChecked = true
    // No reservation means no subagent call is on its way to store a tie.
    if (context.front.reservations.size > 0) await waitForTie(context.front, sessionID, 2000)
    return active()
  }
  return undefined
}

export function parsePendingClaims(raw: unknown): PendingClaim[] {
  if (!Array.isArray(raw)) return []
  return raw.flatMap((value) => {
    const entry = asRecord(value)
    if (typeof entry?.task !== "string" || !entry.task) return []
    return [
      {
        task: entry.task,
        ...(typeof entry.program === "string" && entry.program ? { program: entry.program } : {}),
        at: typeof entry.at === "number" && Number.isFinite(entry.at) ? entry.at : 0,
      },
    ]
  })
}

export function parseTie(raw: unknown): Tie | undefined {
  const entry = asRecord(raw)
  if (typeof entry?.task !== "string" || !entry.task) return undefined
  if (typeof entry.parent !== "string" || !entry.parent) return undefined
  return {
    task: entry.task,
    parent: entry.parent,
    ...(typeof entry.program === "string" && entry.program ? { program: entry.program } : {}),
    since: typeof entry.since === "number" && Number.isFinite(entry.since) ? entry.since : 0,
  }
}
