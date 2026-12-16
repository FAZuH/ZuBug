import { asRecord } from "./json.js"

export const STATE_KEY = "zubug.state.v1"

export interface SessionState {
  agent: string
  project: string
  cursor: number | null
  wakes: number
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
  const sessions = asRecord(asRecord(raw)?.sessions)
  if (!sessions) return state
  for (const [sessionID, value] of Object.entries(sessions)) {
    const record = asRecord(value)
    if (!record) continue
    const agent = typeof record.agent === "string" ? record.agent.trim() : ""
    const project = typeof record.project === "string" ? record.project.trim() : ""
    if (!agent || !project) continue
    state.sessions[sessionID] = {
      agent,
      project,
      cursor: finiteNumber(record.cursor) ?? null,
      wakes: Math.max(0, Math.trunc(finiteNumber(record.wakes) ?? 0)),
    }
  }
  return state
}
