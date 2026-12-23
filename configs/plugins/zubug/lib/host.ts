// What the front layer hands to lib: everything that touches the server or the
// outside world. lib imports nothing from OpenCode.

export type Fetch = (url: string, init: RequestInit) => Promise<Response>

export interface Clock {
  /** Milliseconds since the epoch: claim leases are dates. */
  now(): number
  /** Milliseconds that never step back: retry deadlines. */
  monotonic(): number
  setTimeout(run: () => void, ms: number): unknown
  clearTimeout(timer: unknown): void
}

// Looked up on each call, so a test's fake timers apply.
export const systemClock: Clock = {
  now: () => Date.now(),
  monotonic: () => performance.now(),
  setTimeout: (run, ms) => setTimeout(run, ms),
  clearTimeout: (timer) => clearTimeout(timer as ReturnType<typeof setTimeout>),
}

export interface Storage {
  get(key: string): Promise<unknown>
  set(key: string, value: any): Promise<unknown>
}

export interface SessionFacts {
  agent?: string
  directory?: string
  model?: { id?: unknown; providerID?: unknown }
}

export interface Notification {
  sessionID: string
  description: string
  text: string
  metadata: Record<string, unknown>
  /** Start a turn if the session is idle. */
  resume: boolean
}

/** The run events the watcher follows; `runs` must deliver these. */
export const RUN_EVENTS = [
  "session.execution.started",
  "session.execution.succeeded",
  "session.execution.failed",
  "session.execution.interrupted",
] as const

export interface RunEvent {
  type: string
  data: { sessionID?: unknown; error?: unknown }
}

export interface Host {
  /** Absent: the state lives only as long as the process. */
  storage?: Storage
  /** Puts a notice into a session. May reject. */
  notify(notification: Notification): Promise<unknown>
  /** `null`: the session no longer exists. Throws when the lookup itself failed. */
  session(sessionID: string): Promise<SessionFacts | null>
  /**
   * A new subscription to the run events of all sessions. Its iterator's
   * `return` must end a pending `next`, or a stopped watcher stays subscribed.
   */
  runs(): AsyncIterable<RunEvent>
  clock: Clock
  fetch: Fetch
}
