// The wire shapes of the campaign routes under /plugin/*, and their parsing.
import { asRecord } from "../json.js"

export type Mode = "warn" | "soft" | "force"

export interface ModelRef {
  providerID: string
  id: string
  variant?: string
}

export interface ModelError {
  id: string
  reason: "model" | "quota"
  detail: string
}

export interface Stop {
  scope: "fleet" | "machine"
  cause: "admin" | "budget" | "model" | "quota"
  budget?: string
  machine?: string
  mode: Mode
  since?: string
  interrupt: boolean
}

export interface Limit {
  scope: string
  machine?: string
  budget: string
  limit: number
  used: number
  mode?: Mode
}

export interface Campaign {
  id: string
  status: string
  task_label?: string
  programs: string[]
  instruction?: string
  targets: string[]
  joined_at?: string
  assignment?: { coordinator: boolean; orchestrator: boolean }
  permission_timeout_minutes?: number
}

export interface WarnGrace {
  percent: number
  seconds: number
}

export const DEFAULT_GRACE: WarnGrace = { percent: 120, seconds: 300 }

export interface Tokens {
  input: number
  output: number
  reasoning: number
  cache_read: number
  cache_write: number
}

export interface Ready {
  workspace: boolean
  model: boolean
  context_watch: boolean
}

export interface SessionReport {
  session: string
  parent: string | null
  role: string
  state: "running" | "idle" | "ended"
  counts: boolean
  tokens: Tokens
}

export interface Warning {
  kind: string
  session?: string
  at?: string
  detail?: string
}

export interface CheckIn {
  api: 1
  machine: string
  boot_id: string
  zb_version: string
  ready: Ready
  campaign: string | null
  sessions: SessionReport[]
  slots: string[]
  findings: string[]
  models: ModelRef[]
  current_model: ModelRef | null
  model_error: ModelError | null
  warnings: Warning[]
  applied: string[]
}

export interface OpenRequest {
  id: string
  kind: string
  task?: string
}

export interface Decision {
  id: string
  outcome: string
  message?: string
  task?: string
  answers?: unknown
}

export interface Answer {
  campaign: Campaign | null
  stop: Stop | null
  limits: Limit[]
  warnGrace: WarnGrace
  autoAccept: boolean
  goneSlots: string[]
  openRequests: OpenRequest[]
  decisions: Decision[]
  /** Absent when the server does not support the per-machine model. */
  model?: ModelRef | null
}

const text = (value: unknown): string | undefined => (typeof value === "string" && value !== "" ? value : undefined)
const number = (value: unknown): number | undefined =>
  typeof value === "number" && Number.isFinite(value) ? value : undefined
const texts = (value: unknown): string[] =>
  Array.isArray(value) ? value.filter((one): one is string => typeof one === "string") : []
const mode = (value: unknown): Mode | undefined =>
  value === "warn" || value === "soft" || value === "force" ? value : undefined

export function parseCampaign(raw: unknown): Campaign | undefined {
  const record = asRecord(raw)
  const id = text(record?.id)
  if (!record || !id) return undefined
  const assignment = asRecord(record.assignment)
  return {
    id,
    status: text(record.status) ?? "",
    ...(text(record.task_label) ? { task_label: text(record.task_label)! } : {}),
    programs: texts(record.programs),
    targets: texts(record.targets),
    ...(text(record.instruction) ? { instruction: text(record.instruction)! } : {}),
    ...(text(record.joined_at) ? { joined_at: text(record.joined_at)! } : {}),
    ...(number(record.permission_timeout_minutes) !== undefined
      ? { permission_timeout_minutes: number(record.permission_timeout_minutes)! }
      : {}),
    ...(assignment
      ? { assignment: { coordinator: assignment.coordinator === true, orchestrator: assignment.orchestrator === true } }
      : {}),
  }
}

export function parseModelRef(raw: unknown): ModelRef | undefined {
  const record = asRecord(raw)
  const providerID = text(record?.providerID)
  const id = text(record?.id)
  if (!record || !providerID || !id) return undefined
  const variant = text(record.variant)
  return { providerID, id, ...(variant ? { variant } : {}) }
}

export function parseModelError(raw: unknown): ModelError | undefined {
  const record = asRecord(raw)
  const id = text(record?.id)
  const reason = record?.reason
  const detail = typeof record?.detail === "string" ? record.detail : undefined
  if (!record || !id || (reason !== "model" && reason !== "quota") || detail === undefined) return undefined
  return { id, reason, detail }
}

export function parseStop(raw: unknown): Stop | undefined {
  const record = asRecord(raw)
  if (!record) return undefined
  const budget = text(record.budget)
  const machine = text(record.machine)
  const cause =
    record.cause === "budget"
      ? "budget"
      : record.cause === "model"
        ? "model"
        : record.cause === "quota"
          ? "quota"
          : "admin"
  return {
    scope: record.scope === "machine" ? "machine" : "fleet",
    cause,
    ...(budget ? { budget } : {}),
    ...(machine ? { machine } : {}),
    // A mode this version does not know is taken as the strictest one.
    mode: mode(record.mode) ?? "force",
    ...(text(record.since) ? { since: text(record.since)! } : {}),
    interrupt: record.interrupt === true,
  }
}

export function parseLimits(raw: unknown): Limit[] {
  if (!Array.isArray(raw)) return []
  return raw.flatMap((value) => {
    const record = asRecord(value)
    const budget = text(record?.budget)
    const limit = number(record?.limit)
    if (!record || !budget || limit === undefined) return []
    const stopMode = mode(record.mode)
    const machine = text(record.machine)
    return [
      {
        scope: text(record.scope) ?? "fleet",
        ...(machine ? { machine } : {}),
        budget,
        limit,
        used: number(record.used) ?? 0,
        ...(stopMode ? { mode: stopMode } : {}),
      },
    ]
  })
}

export function parseGrace(raw: unknown): WarnGrace {
  const record = asRecord(raw)
  return {
    percent: number(record?.percent) ?? DEFAULT_GRACE.percent,
    seconds: number(record?.seconds) ?? DEFAULT_GRACE.seconds,
  }
}

const optionalText = (value: unknown): string | undefined =>
  typeof value === "string" && value !== "" ? value : undefined

export function parseOpenRequests(raw: unknown): OpenRequest[] {
  if (!Array.isArray(raw)) return []
  return raw.flatMap((value) => {
    const record = asRecord(value)
    const id = text(record?.id)
    if (!record || !id) return []
    const task = text(record.task)
    return [{ id, kind: text(record.kind) ?? "", ...(task ? { task } : {}) }]
  })
}

export function parseDecisions(raw: unknown): Decision[] {
  if (!Array.isArray(raw)) return []
  return raw.flatMap((value) => {
    const record = asRecord(value)
    const id = text(record?.id)
    const outcome = text(record?.outcome)
    if (!record || !id || !outcome) return []
    const message = optionalText(record.message)
    const task = optionalText(record.task) ?? (typeof record.task === "number" ? String(record.task) : undefined)
    const answers = record.answers !== undefined ? record.answers : record.answer
    return [
      {
        id,
        outcome,
        ...(message ? { message } : {}),
        ...(task ? { task } : {}),
        ...(answers !== undefined ? { answers } : {}),
      },
    ]
  })
}

/** `undefined` for anything that is not a check-in answer. */
export function parseAnswer(raw: unknown): Answer | undefined {
  const record = asRecord(raw)
  if (!record || !("campaign" in record)) return undefined
  const campaign = record.campaign === null ? null : parseCampaign(record.campaign)
  if (campaign === undefined) return undefined
  const model = "model" in record ? (record.model === null ? null : parseModelRef(record.model)) : undefined
  return {
    campaign,
    stop: parseStop(record.stop) ?? null,
    limits: parseLimits(record.limits),
    warnGrace: parseGrace(record.warn_grace),
    autoAccept: record.auto_accept === true,
    goneSlots: texts(record.gone_slots),
    openRequests: parseOpenRequests(record.open_requests),
    decisions: parseDecisions(record.decisions),
    ...(model !== undefined ? { model } : {}),
  }
}

export const NO_TOKENS: Tokens = { input: 0, output: 0, reasoning: 0, cache_read: 0, cache_write: 0 }

/** OpenCode's `{input, output, reasoning, cache: {read, write}}`, never lower than `before`. */
export function raiseTokens(before: Tokens, raw: unknown): Tokens {
  const record = asRecord(raw)
  if (!record) return before
  const cache = asRecord(record.cache)
  const high = (old: number, value: unknown): number => Math.max(old, number(value) ?? 0)
  return {
    input: high(before.input, record.input),
    output: high(before.output, record.output),
    reasoning: high(before.reasoning, record.reasoning),
    cache_read: high(before.cache_read, cache?.read),
    cache_write: high(before.cache_write, cache?.write),
  }
}
