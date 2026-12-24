// Presence heartbeat: keeps one report_presence report per agent on a timer and
// flips the agent's state from session hooks and execution events. It never
// throws into the caller: a failed beat is counted for backoff and handed to
// the log.

export type PresenceState = "busy" | "idle" | "paused"
export type PresenceActivity = "busy" | "idle"

export const HEARTBEAT_INTERVAL_MS = 30_000
// The presence registry marks an agent offline after 120s without a report.
// Capping the retry at the same window bounds recovery after an outage to one
// offline window, at one request per two minutes while the server is down.
export const HEARTBEAT_MAX_BACKOFF_MS = 120_000

export interface PresenceReport {
  agent: string
  // The session that owns the presence row: the first session seen for the
  // agent (the root; subagent sessions aggregate into it and never replace it).
  session: string
  state: PresenceState
}

export type PresenceReporter = (report: PresenceReport) => Promise<void>

export interface HeartbeatOptions {
  report: PresenceReporter
  intervalMs?: number
  maxBackoffMs?: number
  onError?: (error: unknown) => void
}

export interface Heartbeat {
  activity(agent: string, sessionID: string, activity: PresenceActivity): void
  setState(agent: string, state: PresenceState): void
  // The session now counts for another agent.
  forget(agent: string, sessionID: string): void
  stateOf(agent: string): PresenceState | undefined
  // The sessions contributing to an agent's state, owner first. Idle
  // non-owner sessions are pruned after each beat.
  sessionsOf(agent: string): readonly string[]
  stop(): void
}

interface TrackedAgent {
  owner: string
  sessions: Map<string, PresenceActivity>
  paused: boolean
  // The last effective state, so only a real transition schedules a beat.
  effective: PresenceState | undefined
}

interface TimerHandle {
  unref?: () => void
}

export function createHeartbeat(options: HeartbeatOptions): Heartbeat {
  const intervalMs = options.intervalMs ?? HEARTBEAT_INTERVAL_MS
  const maxBackoffMs = options.maxBackoffMs ?? HEARTBEAT_MAX_BACKOFF_MS
  const agents = new Map<string, TrackedAgent>()
  let timer: ReturnType<typeof setTimeout> | undefined
  let running = false
  let pending = false
  let failures = 0
  let stopped = false

  const log = (error: unknown): void => {
    try {
      options.onError?.(error)
    } catch {
      // logging never fails a beat
    }
  }

  const clear = (): void => {
    if (timer === undefined) return
    clearTimeout(timer)
    timer = undefined
  }

  const schedule = (delay: number): void => {
    if (stopped) return
    clear()
    const handle = setTimeout(() => void cycle(), delay)
    ;(handle as TimerHandle).unref?.()
    timer = handle
  }

  // One row per agent: busy if any of its sessions is busy, paused when the
  // pause seam set it, idle otherwise.
  const aggregate = (tracked: TrackedAgent): PresenceState => {
    if (tracked.paused) return "paused"
    for (const state of tracked.sessions.values()) if (state === "busy") return "busy"
    return "idle"
  }

  const beat = async (): Promise<boolean> => {
    let ok = true
    for (const [agent, tracked] of agents) {
      try {
        await options.report({ agent, session: tracked.owner, state: aggregate(tracked) })
      } catch (error) {
        ok = false
        log(error)
      }
      // An idle non-owner session contributes nothing; its next hook re-adds
      // it. This keeps the map bounded by the sessions running right now.
      for (const [sessionID, state] of tracked.sessions) {
        if (sessionID !== tracked.owner && state === "idle") tracked.sessions.delete(sessionID)
      }
    }
    return ok
  }

  const cycle = async (): Promise<void> => {
    if (stopped) return
    if (running) {
      pending = true
      return
    }
    running = true
    let ok = true
    try {
      ok = await beat()
    } catch (error) {
      ok = false
      log(error)
    } finally {
      running = false
    }
    failures = ok ? 0 : failures + 1
    schedule(failures === 0 ? intervalMs : Math.min(intervalMs * 2 ** failures, maxBackoffMs))
    if (pending) {
      pending = false
      if (failures === 0) {
        clear()
        void cycle()
      }
    }
  }

  const requestBeat = (): void => {
    if (stopped) return
    if (running) {
      pending = true
      return
    }
    // A failed beat keeps its backoff: a state change never retries sooner.
    if (failures > 0) return
    clear()
    void cycle()
  }

  // Recomputes the effective state and beats only on a transition.
  const refresh = (agent: string): void => {
    const tracked = agents.get(agent)
    if (!tracked) return
    const state = aggregate(tracked)
    if (state === tracked.effective) return
    tracked.effective = state
    requestBeat()
  }

  const tracked = (agent: string, sessionID: string): TrackedAgent => {
    let entry = agents.get(agent)
    if (!entry) {
      entry = { owner: sessionID, sessions: new Map(), paused: false, effective: undefined }
      agents.set(agent, entry)
    }
    return entry
  }

  return {
    activity(agent, sessionID, activity) {
      const entry = tracked(agent, sessionID)
      if (entry.sessions.get(sessionID) === activity) return
      entry.sessions.set(sessionID, activity)
      refresh(agent)
    },
    setState(agent, state) {
      const entry = agents.get(agent)
      if (!entry) return
      entry.paused = state === "paused"
      refresh(agent)
    },
    forget(agent, sessionID) {
      const entry = agents.get(agent)
      if (!entry) return
      entry.sessions.delete(sessionID)
      if (entry.owner === sessionID) {
        const next = entry.sessions.keys().next().value
        if (next === undefined) {
          agents.delete(agent)
          return
        }
        entry.owner = next
      }
      refresh(agent)
    },
    stateOf(agent) {
      const entry = agents.get(agent)
      return entry ? aggregate(entry) : undefined
    },
    sessionsOf(agent) {
      const entry = agents.get(agent)
      return entry ? [...entry.sessions.keys()] : []
    },
    stop() {
      stopped = true
      clear()
      agents.clear()
    },
  }
}
