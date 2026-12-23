export const MAX_NOTIFIED_IDS = 200

// Green for a chief, purple for a session that watches the review channel,
// blue for everybody else.
export type Colour = "green" | "purple" | "blue"
const COLOURS: readonly string[] = ["green", "purple", "blue"]
const colourOrUndefined = (value: unknown): Colour | undefined =>
  typeof value === "string" && COLOURS.includes(value) ? (value as Colour) : undefined

export interface Mailbox {
  name: string
  // Board's inbox cursor: opaque, and null until the first read.
  cursor: string | null
  // The colour of this name's avatar; absent until it is worked out.
  colour?: Colour
}

export interface Claim {
  task: string
  epoch: number
  // Shown once, by the claim. Every later write by the holder needs it.
  token: string
  until: string
  lease: number
  /** The lease ran out and the claim is kept for `TaskHooks.claimLost`. */
  lapsed?: true
}

export interface ToldThread {
  thread: string
  // Who sent the latest news in it.
  from: string
}

export interface SessionState extends Mailbox {
  channel: string
  intro?: string
  wakes: number
  // What this session was already told, newest last. The cursor covers the
  // normal path; the ring covers replays after the cursor is rebuilt.
  notified: string[]
  // Other names this session reads for, such as its old one after a lost state.
  watches: Mailbox[]
  claims: Claim[]
  // Threads told since the last successful run, latest news per thread: a
  // failed run owes each of them an answer.
  pending: ToldThread[]
  // Threads a failed run already reported. A successful run clears it.
  reported: string[]
}

export interface State {
  sessions: Record<string, SessionState>
}

export function hasNotified(entry: { notified: string[] }, key: string): boolean {
  return entry.notified.includes(key)
}

export function markNotified(entry: { notified: string[] }, key: string): void {
  if (entry.notified.includes(key)) return
  entry.notified.push(key)
  if (entry.notified.length > MAX_NOTIFIED_IDS) entry.notified.splice(0, entry.notified.length - MAX_NOTIFIED_IDS)
}

const record = (value: unknown): Record<string, unknown> =>
  value !== null && typeof value === "object" && !Array.isArray(value) ? (value as Record<string, unknown>) : {}
const list = (value: unknown): unknown[] => (Array.isArray(value) ? value : [])
const cursorOf = (value: unknown): string | null => (typeof value === "string" && value !== "" ? value : null)

/** What storage held, keeping only entries this version understands. */
export function parseState(raw: unknown): State {
  const sessions: State["sessions"] = {}
  for (const [sessionID, value] of Object.entries(record(record(raw).sessions))) {
    const entry = record(value)
    if (typeof entry.name !== "string" || typeof entry.channel !== "string") continue
    const colour = colourOrUndefined(entry.colour)
    sessions[sessionID] = {
      name: entry.name,
      channel: entry.channel,
      ...(typeof entry.intro === "string" ? { intro: entry.intro } : {}),
      ...(colour ? { colour } : {}),
      cursor: cursorOf(entry.cursor),
      // A restart re-arms the budget: an idle session that had spent it would
      // never wake, so it could never earn it back.
      wakes: 0,
      notified: list(entry.notified)
        .filter((key): key is string => typeof key === "string")
        .slice(-MAX_NOTIFIED_IDS),
      watches: list(entry.watches).flatMap((value) => {
        const watch = record(value)
        const watchColour = colourOrUndefined(watch.colour)
        return typeof watch.name === "string"
          ? [{ name: watch.name, cursor: cursorOf(watch.cursor), ...(watchColour ? { colour: watchColour } : {}) }]
          : []
      }),
      claims: list(entry.claims).flatMap((value) => {
        const { task, epoch, token, until, lease, lapsed } = record(value)
        return typeof task === "string" &&
          typeof epoch === "number" &&
          typeof token === "string" &&
          typeof until === "string" &&
          typeof lease === "number"
          ? [{ task, epoch, token, until, lease, ...(lapsed === true ? { lapsed } : {}) }]
          : []
      }),
      pending: list(entry.pending).flatMap((value) => {
        const told = record(value)
        return typeof told.thread === "string" && typeof told.from === "string" ? [{ thread: told.thread, from: told.from }] : []
      }),
      reported: list(entry.reported).filter((id): id is string => typeof id === "string"),
    }
  }
  return { sessions }
}
