import { MAX_NOTIFIED } from "./events.js"
import { asRecord } from "./json.js"

export const STATE_KEY = "zubug.state.v1"

// The poller's per-agent slice. Events are addressed to an agent and the ack
// is agent-wide, so the cursor, the wake budget and the dedupe ring belong to
// the agent: one poll and one budget, however many sessions it has.
export interface AgentEventsState {
  cursor: number | null
  wakes: number
  // Bounded ring of injected event seqs: a redelivery is never injected twice.
  notified: number[]
  // An old name whose sessions took this one: polled until nothing is queued.
  movedTo?: string
}

export interface SessionState {
  agent: string
  project: string
  // Last activity (ms since epoch): the newest session of an agent receives
  // its notices, and long-idle entries are pruned.
  last_active: number
}

export interface PluginState {
  sessions: Record<string, SessionState>
  agents: Record<string, AgentEventsState>
}

function finiteNumber(value: unknown): number | undefined {
  return typeof value === "number" && Number.isFinite(value) ? value : undefined
}

function parseEventsState(record: Record<string, unknown>): AgentEventsState {
  return {
    cursor: finiteNumber(record.cursor) ?? null,
    wakes: Math.max(0, Math.trunc(finiteNumber(record.wakes) ?? 0)),
    notified: Array.isArray(record.notified)
      ? record.notified
          .map((seq) => finiteNumber(seq))
          .filter((seq): seq is number => seq !== undefined)
          .slice(-MAX_NOTIFIED)
      : [],
    ...(typeof record.movedTo === "string" && record.movedTo ? { movedTo: record.movedTo } : {}),
  }
}

// Defensive load: anything malformed is dropped instead of failing setup. The
// pre-per-agent shape kept cursor/wakes/notified on the session entry; the
// first session of an agent seeds that agent's event state.
export function parseState(raw: unknown): PluginState {
  const state: PluginState = { sessions: {}, agents: {} }
  const record = asRecord(raw)
  if (!record) return state
  const agents = asRecord(record.agents)
  const sessions = asRecord(record.sessions)
  for (const [sessionID, value] of Object.entries(sessions ?? {})) {
    const entry = asRecord(value)
    if (!entry) continue
    const agent = typeof entry.agent === "string" ? entry.agent.trim() : ""
    const project = typeof entry.project === "string" ? entry.project.trim() : ""
    if (!agent || !project) continue
    state.sessions[sessionID] = {
      agent,
      project,
      // A pre-upgrade entry has no stamp: treat it as active now so the
      // first prune does not wipe the state it just migrated.
      last_active: finiteNumber(entry.last_active) ?? Date.now(),
    }
    if (!agents && !state.agents[agent]) state.agents[agent] = parseEventsState(entry)
  }
  for (const [agent, value] of Object.entries(agents ?? {})) {
    const entry = asRecord(value)
    if (!agent.trim() || !entry) continue
    state.agents[agent] = parseEventsState(entry)
  }
  return state
}
