// What this front layer keeps about sessions, beside lib's own state. One copy
// per process and server: lib polls with one instance, tools run in any.
import type { Claim } from "../../lib/state.js"
import type { Notification, Storage } from "../../lib/host.js"
import type { Message } from "../../lib/board.js"
import { asRecord } from "../json.js"

export interface Wait {
  kind: string
  hunt?: string
}

export interface FrontSession {
  name: string
  parent?: string
  /** Wakes since the last prompt. */
  wakes: number
  /** When the session last ran or used a tool. */
  lastRun: number
  waits: Wait[]
  /** Ready tasks already named to a waiting session, as `<id>:<epoch>`. */
  announced: string[]
  /** Notices a paused agent gets after it is resumed. */
  held: Notification[]
  /** Ran-out claims of a session that left the watcher, for a late finish. */
  stash: Claim[]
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
  joining: Map<string, Promise<unknown>>
  /** One hunt never changes its program. */
  hunts: Map<string, { id: string; program: string }>
  snapshot?: Promise<Snapshot>
  /** Who already used `snapshot`: the same session asking again starts a new round. */
  served: Set<string>
  /** Tasks seen left once: a release takes the name off a moment after the board action. */
  suspects: Set<string>
  /** Rounds in a row a session had nothing to be watched for. */
  idle: Map<string, number>
}

/** Agents the operator paused, by name, across every instance in the process. */
export function pausedNames(): Set<string> {
  const realm = globalThis as { [key: symbol]: Set<string> | undefined }
  return (realm[Symbol.for("zubug.paused.v1")] ??= new Set())
}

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
      ...(typeof entry.parent === "string" ? { parent: entry.parent } : {}),
      wakes: 0,
      lastRun,
      waits,
      announced: listOf<string>(entry.announced),
      held: listOf<Notification>(entry.held),
      stash: listOf<Claim>(entry.stash),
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
    joining: new Map(),
    hunts: new Map(),
    served: new Set(),
    suspects: new Set(),
    idle: new Map(),
  })
  front.users++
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
