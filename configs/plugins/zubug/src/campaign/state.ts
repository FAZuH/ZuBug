// What the campaign code keeps in ctx.storage, so that a restart keeps the stop.
import { asRecord } from "../json.js"
import {
  DEFAULT_GRACE,
  NO_TOKENS,
  parseCampaign,
  parseGrace,
  parseLimits,
  parseModelError,
  parseModelRef,
  parseStop,
  type Campaign,
  type Limit,
  type ModelError,
  type ModelRef,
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
  /** The server said this machine is no longer the campaign coordinator. */
  stopped?: boolean
  /** The server sent no assignment for the running campaign; the session waits. */
  suspended?: boolean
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
  /** The pending board claim this subagent call reserved, if any. */
  task?: string
  campaign: string
  /** When it was granted, ms. */
  at: number
  /** How many runs the subagent had finished then. */
  ends: number
}

export type RequestKind = "permission" | "question" | "needs_you"

/** One request sent or waiting to be sent to the server. */
export interface PendingRequest {
  id: string
  kind: RequestKind
  campaign: string
  session: string
  /** OpenCode's permission requestID or formID. */
  opencode?: string
  /** Form field keys and kinds, in the order of the contract's questions. */
  keys?: string[]
  multiple?: boolean[]
  tool?: string
  target?: string
  detail?: string
  questions?: unknown[]
  /** A needs-you request's board task and the board name that blocked it. */
  task?: string
  by?: string
  /** Whether the server accepted the PUT. */
  sent: boolean
  /** A PUT was attempted, so the server may hold this request even without a response. */
  attempted?: boolean
  /** When the PUT succeeded, ms. */
  sentAt?: number
  /** The server refused the PUT: refuse OpenCode with this reason, do not resend. */
  refused?: string
  /** Answered or cancelled locally: DELETE the server request, then drop it. */
  closing?: boolean
  created: number
  deadline?: number
  /** When its board block was last extended, ms. */
  extendedAt?: number
}

export interface RefillState {
  /** The campaign this state belongs to. */
  campaign: string
  /** Consecutive nudges that did not get a new subagent started. */
  failures: number
  /** When the last nudge was sent, ms. */
  lastAt?: number
  /** Slots held when the last nudge was sent. */
  slots?: number
  /** Whether the last nudge was delivered. */
  delivered?: boolean
  /** A new subagent started since the last nudge, so that nudge is not a failure. */
  progress?: boolean
  /** Gave up nudging; the warning is reported. */
  gaveUp?: boolean
  /** When it gave up, ms. */
  gaveUpAt?: number
}

export interface ReadyWakeState {
  /** The campaign this state belongs to. */
  campaign: string
  /** Ready campaign tasks seen at the last check. */
  count: number
  /** A drop below the cap was already woken for. */
  woken: boolean
  /** A drop below the cap happened while no slot was free. */
  pending?: boolean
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
  /** Permissions, questions and needs-you requests, by server id. */
  pending: Record<string, PendingRequest>
  /** The server's auto-accept switch, as last heard. */
  autoAccept: boolean
  /** Keeping the machine's subagent cap filled. */
  refill?: RefillState
  /** Waking the coordinator when few ready tasks are left. */
  readyWake?: ReadyWakeState
  /** The chosen model the server last sent; absent until it sends one. */
  chosenModel?: ModelRef | null
  /** The model last applied to each session, by session id. */
  modelApplied: Record<string, string>
  /** A model/quota failure not yet acknowledged by a machine stop. */
  modelError?: ModelError
  /** The model the plugin last applied, for check-in. */
  currentModel?: ModelRef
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
  pending: {},
  autoAccept: false,
  modelApplied: {},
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
  state.autoAccept = record.autoAccept === true
  if ("chosenModel" in record) {
    state.chosenModel = record.chosenModel === null ? null : parseModelRef(record.chosenModel)
  }
  for (const [sessionID, value] of Object.entries(asRecord(record.modelApplied) ?? {})) {
    if (typeof value === "string" && value) state.modelApplied[sessionID] = value
  }
  state.modelError = parseModelError(record.modelError)
  state.currentModel = parseModelRef(record.currentModel)
  const refill = asRecord(record.refill)
  if (refill && typeof refill.campaign === "string" && refill.campaign) {
    state.refill = {
      campaign: refill.campaign,
      failures: number(refill.failures) ?? 0,
      ...(number(refill.lastAt) !== undefined ? { lastAt: number(refill.lastAt)! } : {}),
      ...(number(refill.slots) !== undefined ? { slots: number(refill.slots)! } : {}),
      ...(typeof refill.delivered === "boolean" ? { delivered: refill.delivered } : {}),
      ...(refill.progress === true ? { progress: true } : {}),
      ...(refill.gaveUp === true ? { gaveUp: true } : {}),
      ...(number(refill.gaveUpAt) !== undefined ? { gaveUpAt: number(refill.gaveUpAt)! } : {}),
    }
  }
  const readyWake = asRecord(record.readyWake)
  if (readyWake && typeof readyWake.campaign === "string" && readyWake.campaign) {
    state.readyWake = {
      campaign: readyWake.campaign,
      count: number(readyWake.count) ?? 0,
      woken: readyWake.woken === true,
      ...(readyWake.pending === true ? { pending: true } : {}),
    }
  }
  for (const [id, value] of Object.entries(asRecord(record.pending) ?? {})) {
    const entry = asRecord(value)
    if (!entry || typeof entry.id !== "string" || entry.id !== id) continue
    const kind = entry.kind
    if (kind !== "permission" && kind !== "question" && kind !== "needs_you") continue
    if (typeof entry.campaign !== "string" || typeof entry.session !== "string") continue
    state.pending[id] = {
      id,
      kind,
      campaign: entry.campaign,
      session: entry.session,
      ...(typeof entry.opencode === "string" ? { opencode: entry.opencode } : {}),
      ...(Array.isArray(entry.keys) ? { keys: texts(entry.keys) } : {}),
      ...(Array.isArray(entry.multiple)
        ? { multiple: entry.multiple.map((one) => one === true) }
        : {}),
      ...(typeof entry.tool === "string" ? { tool: entry.tool } : {}),
      ...(typeof entry.target === "string" ? { target: entry.target } : {}),
      ...(typeof entry.detail === "string" ? { detail: entry.detail } : {}),
      ...(Array.isArray(entry.questions)
        ? { questions: entry.questions.filter((one) => asRecord(one) !== undefined) }
        : {}),
      ...(typeof entry.task === "string" ? { task: entry.task } : {}),
      ...(typeof entry.by === "string" ? { by: entry.by } : {}),
      sent: entry.sent === true,
      ...(entry.attempted === true ? { attempted: true } : {}),
      ...(number(entry.sentAt) !== undefined ? { sentAt: number(entry.sentAt)! } : {}),
      ...(typeof entry.refused === "string" ? { refused: entry.refused } : {}),
      ...(entry.closing === true ? { closing: true } : {}),
      created: number(entry.created) ?? 0,
      ...(number(entry.deadline) !== undefined ? { deadline: number(entry.deadline)! } : {}),
      ...(number(entry.extendedAt) !== undefined ? { extendedAt: number(entry.extendedAt)! } : {}),
    }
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
      ...(entry.stopped === true ? { stopped: true } : {}),
      ...(entry.suspended === true ? { suspended: true } : {}),
    }
  }
  for (const [id, value] of Object.entries(asRecord(record.slots) ?? {})) {
    const slot = asRecord(value)
    if (typeof slot?.session !== "string" || typeof slot.campaign !== "string") continue
    state.slots[id] = {
      session: slot.session,
      ...(typeof slot.child === "string" ? { child: slot.child } : {}),
      ...(typeof slot.task === "string" ? { task: slot.task } : {}),
      campaign: slot.campaign,
      at: number(slot.at) ?? 0,
      ends: number(slot.ends) ?? 0,
    }
  }
  return state
}
