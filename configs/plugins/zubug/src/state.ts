import { asRecord } from "./json.js"

export const STATE_KEY = "zubug.state.v1"

export interface SessionState {
  agent: string
  project: string
  // Last activity (ms since epoch).
  last_active: number
}

export interface PluginState {
  sessions: Record<string, SessionState>
}

function finiteNumber(value: unknown): number | undefined {
  return typeof value === "number" && Number.isFinite(value) ? value : undefined
}

// Defensive load: anything malformed is dropped instead of failing setup.
export function parseState(raw: unknown): PluginState {
  const state: PluginState = { sessions: {} }
  const record = asRecord(raw)
  if (!record) return state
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
      // A pre-upgrade entry has no stamp: treat it as active now so it is not
      // dropped as stale on load.
      last_active: finiteNumber(entry.last_active) ?? Date.now(),
    }
  }
  return state
}
