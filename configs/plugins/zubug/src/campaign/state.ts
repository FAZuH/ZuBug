// What the campaign code keeps in ctx.storage, so that a restart keeps the stop.
import { asRecord } from "../json.js"
import {
  DEFAULT_GRACE,
  NO_TOKENS,
  parseCampaign,
  parseGrace,
  parseLimits,
  parseStop,
  type Campaign,
  type Limit,
  type Stop,
  type Tokens,
  type WarnGrace,
} from "./protocol.js"

export type RootRole = "coordinator" | "orchestrator"

export interface CampaignSession {
  /** A root the plugin registered, or one of its descendants. */
  role: RootRole | "member"
  parent?: string
  agent?: string
  /** The campaign it was created for. */
  campaign: string
  /** Under the hunting pipeline: budgets count it and stops reach it. */
  counts: boolean
  tokens: Tokens
  /** No further model turns. */
  latched?: boolean
  /** Its campaign ended or was replaced. */
  over?: boolean
  /** It finished and has nothing running. */
  ended?: boolean
  /** The server has heard that it ended. */
  reported?: boolean
  /** When it was last told to wrap up, ms. */
  warnedAt?: number
}

export interface RootRecord {
  /** The session created for a campaign role. */
  id: string
  /** Whether its opening brief was delivered. */
  briefed: boolean
}

export type CampaignRoots = Partial<Record<RootRole, RootRecord>>

export interface Slot {
  /** Who started the subagent. */
  session: string
  /** The subagent, once it exists. */
  child?: string
  campaign: string
  /** When it was granted, ms. */
  at: number
  /** How many runs the subagent had finished then. */
  ends: number
}

export interface CampaignState {
  campaign: Campaign | null
  /** Sessions created for a campaign's roles, so a restart creates none twice. */
  roots: Record<string, CampaignRoots>
  sessions: Record<string, CampaignSession>
  /** The server's stop, as last heard. */
  stop: Stop | null
  /** When that stop was first heard, ms. */
  stopSeenAt?: number
  /** When the local estimate first reached a limit, ms. */
  localSince?: number
  /** The campaign a stop was in force for, until it is lifted. */
  stoppedFor?: string
  limits: Limit[]
  warnGrace: WarnGrace
  /** The last successful check-in, ms, and the counted tokens it reported. */
  syncedAt?: number
  syncedTokens: number
  slots: Record<string, Slot>
  findings: string[]
  /** Decision ids already acted on. */
  applied: string[]
}

export const emptyState = (): CampaignState => ({
  campaign: null,
  roots: {},
  sessions: {},
  stop: null,
  limits: [],
  warnGrace: DEFAULT_GRACE,
  syncedTokens: 0,
  slots: {},
  findings: [],
  applied: [],
})

const number = (value: unknown): number | undefined =>
  typeof value === "number" && Number.isFinite(value) ? value : undefined
const texts = (value: unknown): string[] =>
  Array.isArray(value) ? value.filter((one): one is string => typeof one === "string") : []

export function parseCampaignState(raw: unknown): CampaignState {
  const state = emptyState()
  const record = asRecord(raw)
  if (!record) return state
  state.campaign = parseCampaign(record.campaign) ?? null
  state.stop = parseStop(record.stop) ?? null
  state.stopSeenAt = number(record.stopSeenAt)
  state.localSince = number(record.localSince)
  if (typeof record.stoppedFor === "string") state.stoppedFor = record.stoppedFor
  state.limits = parseLimits(record.limits)
  state.warnGrace = parseGrace(record.warnGrace)
  state.syncedAt = number(record.syncedAt)
  state.syncedTokens = number(record.syncedTokens) ?? 0
  state.findings = texts(record.findings)
  state.applied = texts(record.applied)
  for (const [campaign, value] of Object.entries(asRecord(record.roots) ?? {})) {
    const roles = asRecord(value)
    if (!roles) continue
    const roots: CampaignRoots = {}
    for (const role of ["coordinator", "orchestrator"] as const) {
      const entry = asRecord(roles[role])
      if (typeof entry?.id === "string" && entry.id) {
        roots[role] = { id: entry.id, briefed: entry.briefed === true }
      }
    }
    if (Object.keys(roots).length > 0) state.roots[campaign] = roots
  }
  for (const [sessionID, value] of Object.entries(asRecord(record.sessions) ?? {})) {
    const entry = asRecord(value)
    const role = entry?.role
    if (!entry || typeof entry.campaign !== "string") continue
    if (role !== "coordinator" && role !== "orchestrator" && role !== "member") continue
    state.sessions[sessionID] = {
      role,
      ...(typeof entry.parent === "string" ? { parent: entry.parent } : {}),
      ...(typeof entry.agent === "string" ? { agent: entry.agent } : {}),
      campaign: entry.campaign,
      counts: entry.counts === true,
      tokens: { ...NO_TOKENS, ...(asRecord(entry.tokens) as Partial<Tokens> | undefined) },
      latched: entry.latched === true,
      over: entry.over === true,
      ended: entry.ended === true,
      reported: entry.reported === true,
      ...(number(entry.warnedAt) !== undefined ? { warnedAt: number(entry.warnedAt)! } : {}),
    }
  }
  for (const [id, value] of Object.entries(asRecord(record.slots) ?? {})) {
    const slot = asRecord(value)
    if (typeof slot?.session !== "string" || typeof slot.campaign !== "string") continue
    state.slots[id] = {
      session: slot.session,
      ...(typeof slot.child === "string" ? { child: slot.child } : {}),
      campaign: slot.campaign,
      at: number(slot.at) ?? 0,
      ends: number(slot.ends) ?? 0,
    }
  }
  return state
}
