// What this front layer keeps about sessions, beside lib's own state. One copy
// per process and server: lib polls with one instance, tools run in any.
import type { Claim } from "../../lib/state.js"
import type { Notification, Storage } from "../../lib/host.js"
import type { Message } from "../../lib/board.js"
import { asRecord } from "../json.js"
import { parsePendingClaims, parseTie, type PendingClaim, type Tie } from "./ties.js"
import type { BoardTimes } from "./times.js"

export interface Wait {
  kind: string
  hunt?: string
}

export interface ProgramPost {
  id: string
  channel: string
  from: string
  /** Posted by the plugin itself. */
  auto: boolean
  text: string
}

export interface FrontSession {
  name: string
  /** The session's agent, "" for none; absent until it was looked up. The name may not say. */
  agent?: string
  parent?: string
  /** Wakes since the last prompt. */
  wakes: number
  /** Campaign wakes in a row without work since the last prompt or work. */
  idleWakes?: number
  /** When the idle wake count reached its limit, ms. */
  idleWakesAt?: number
  /** When the session last ran or used a tool. */
  lastRun: number
  waits: Wait[]
  /** Ready tasks already named to a waiting session, as `<id>:<epoch>`. */
  announced: string[]
  /** Notices a paused agent gets after it is resumed. */
  held: Notification[]
  /** Ran-out claims of a session that left the watcher, for a late finish. */
  stash: Claim[]
  /** Program channels the session follows. */
  following: string[]
  /** Program posts not told yet. */
  news: ProgramPost[]
  /** Program posts told since the last prompt. */
  shown: number
  /** Program posts left out and not yet counted to the session. */
  unshown: number
  /** A count was told at the limit since the last prompt. */
  counted: boolean
  /** Program messages already queued, and mentions already left to lib. */
  seen: string[]
  mentions: string[]
  /** Claims this session made and has not tied to a subagent yet. */
  pendingClaims?: PendingClaim[]
  /** The parent's claim this subagent holds. */
  claim?: Tie
  /** The program this subagent was tied to; `null` for a task without one. */
  tiedProgram?: string | null
  /** The task thread this subagent follows because of its tie. */
  tieFollow?: string
  /** The first board call already waited for its tie. */
  tieChecked?: boolean
  /** The parent was told this subagent ended. */
  ended?: boolean
}

export interface Snapshot {
  at: number
  tasks: Message[]
}

export interface Front {
  /** Instances sharing this copy; the last one to stop drops it. */
  users: number
  sessions: Record<string, FrontSession>
  loaded?: Promise<void>
  /** One hunt never changes its program. */
  hunts: Map<string, { id: string; program: string }>
  /** The tasks of the last completed board snapshot, before the next round. */
  lastTasks?: Message[]
  snapshot?: Promise<Snapshot>
  /** Who already used `snapshot`: the same session asking again starts a new round. */
  served: Set<string>
  /** Tasks seen left once: a release takes the name off a moment after the board action. */
  suspects: Set<string>
  /** Rounds in a row a session had nothing to be watched for. */
  idle: Map<string, number>
  /** Task actions running, by name: no poll joins a program channel meanwhile. */
  acting: Map<string, number>
  /** The last channel sync of a name, so that two never overlap. */
  syncs: Map<string, Promise<unknown>>
  /** By session id, the last task action or post: a model may call several in one step. */
  turns: Map<string, Promise<unknown>>
  /** The board times, shared by every instance of this server in the process. */
  times?: { value: BoardTimes; at: number; loading?: Promise<void> }
  /** Claim actions on one task, one at a time. */
  claimLocks: Map<string, Promise<unknown>>
  /** Children waiting for their tie to be stored. */
  tieWaiters: Map<string, Set<() => void>>
  /** Pending claims reserved by a subagent call, by call id. */
  reservations: Map<string, string>
}

/** Agents the operator paused, by name, across every instance in the process. */
export function pausedNames(): Set<string> {
  const realm = globalThis as { [key: symbol]: Set<string> | undefined }
  return (realm[Symbol.for("zubug.paused.v1")] ??= new Set())
}

export const programState = () => ({
  following: [] as string[],
  news: [] as ProgramPost[],
  shown: 0,
  unshown: 0,
  counted: false,
  seen: [] as string[],
  mentions: [] as string[],
})

const KEEP_MS = 7 * 24 * 60 * 60_000

const listOf = <T>(value: unknown): T[] => (Array.isArray(value) ? (value as T[]) : [])

function parse(raw: unknown, now: number): Record<string, FrontSession> {
  const sessions: Record<string, FrontSession> = {}
  for (const [sessionID, value] of Object.entries(asRecord(asRecord(raw)?.sessions) ?? {})) {
    const entry = asRecord(value)
    if (typeof entry?.name !== "string") continue
    const lastRun = typeof entry.lastRun === "number" ? entry.lastRun : now
    const waits = listOf<Wait>(entry.waits)
    if (now - lastRun > KEEP_MS && waits.length === 0) continue
    sessions[sessionID] = {
      name: entry.name,
      ...(typeof entry.agent === "string" ? { agent: entry.agent } : {}),
      ...(typeof entry.parent === "string" ? { parent: entry.parent } : {}),
      wakes: 0,
      idleWakes: 0,
      lastRun,
      waits,
      announced: listOf<string>(entry.announced),
      held: listOf<Notification>(entry.held),
      stash: listOf<Claim>(entry.stash),
      ...programState(),
      following: listOf<string>(entry.following),
      news: listOf<ProgramPost>(entry.news),
      shown: typeof entry.shown === "number" ? entry.shown : 0,
      unshown: typeof entry.unshown === "number" ? entry.unshown : 0,
      counted: entry.counted === true,
      seen: listOf<string>(entry.seen),
      mentions: listOf<string>(entry.mentions),
      ...(entry.pendingClaims !== undefined ? { pendingClaims: parsePendingClaims(entry.pendingClaims) } : {}),
      ...(entry.claim !== undefined ? { claim: parseTie(entry.claim) } : {}),
      ...(entry.tiedProgram === null
        ? { tiedProgram: null }
        : typeof entry.tiedProgram === "string"
          ? { tiedProgram: entry.tiedProgram }
          : {}),
      ...(typeof entry.tieFollow === "string" ? { tieFollow: entry.tieFollow } : {}),
      ...(entry.tieChecked === true ? { tieChecked: true } : {}),
      ...(entry.ended === true ? { ended: true } : {}),
    }
  }
  return sessions
}

export async function openFront(url: string, storage: Storage | undefined, now: () => number) {
  const key = `zubug.board.front.v1:${url}`
  const realm = globalThis as { [key: symbol]: Front | undefined }
  const front: Front = (realm[Symbol.for(key)] ??= {
    users: 0,
    sessions: {},
    hunts: new Map(),
    served: new Set(),
    suspects: new Set(),
    idle: new Map(),
    acting: new Map(),
    syncs: new Map(),
    turns: new Map(),
    claimLocks: new Map(),
    tieWaiters: new Map(),
    reservations: new Map(),
  })
  front.users++
  // A hot reload keeps the object an older version made.
  front.acting ??= new Map()
  front.syncs ??= new Map()
  front.turns ??= new Map()
  front.claimLocks ??= new Map()
  front.tieWaiters ??= new Map()
  front.reservations ??= new Map()
  for (const session of Object.values(front.sessions)) Object.assign(session, { ...programState(), ...session })
  await (front.loaded ??= (async () => {
    try {
      Object.assign(front.sessions, parse(await storage?.get(key), now()))
    } catch {
      // Without storage the state lives as long as the process.
    }
  })())
  const save = async (): Promise<void> => {
    try {
      await storage?.set(key, JSON.parse(JSON.stringify({ sessions: front.sessions })))
    } catch {
      // As above.
    }
  }
  const close = (): void => {
    if (--front.users === 0 && realm[Symbol.for(key)] === front) delete realm[Symbol.for(key)]
  }
  return { front, save, close }
}
