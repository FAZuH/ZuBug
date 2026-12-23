// Addressed agent events: the poll side of the server->agent channel. Each
// event becomes one fenced, body-free notice; a wake budget bounds how many
// notices may wake the agent between two user prompts; a bounded ring of seqs
// keeps a redelivery from being injected twice; and the cursor only moves past
// what was handled, so a deferred event comes back on a later poll.

import { asRecord } from "./json.js"

export const EVENT_POLL_INTERVAL_MS = 5_000
// A poll is cheap and events are durable, so one minute of backoff is enough.
export const EVENT_POLL_MAX_BACKOFF_MS = 60_000
export const EVENT_PAGE_LIMIT = 50
// At most this many wake injections between two user prompts; the rest wait
// unacked for the next prompt to re-arm the budget.
export const MAX_WAKES = 10
// Bounded ring of injected seqs: the cursor covers the normal path, the ring
// covers a redelivery after a failed ack or a restart.
export const MAX_NOTIFIED = 200

export type ControlAction = "pause" | "resume" | "stop" | "message" | "focus_lane"

export interface Notice {
  text: string
  description: string
  metadata: Record<string, unknown>
  // Set for a control notice the plugin also acts on.
  control?: ControlAction
}

export interface EventPage {
  events: unknown[]
  nextCursor?: number
  // The newest seq the server holds; the resume point after retention pruned
  // a cursor.
  latestCursor?: number
}

// The poller's persisted slice of a session entry.
export interface EventState {
  cursor: number | null
  wakes: number
  notified: number[]
}

export interface ProcessResult {
  // Highest seq handled in this page: the caller acks through it and stores
  // it as the cursor. It never passes an event left for later.
  handled: number
  injected: number
  // An event was left unacked because the wake budget is spent.
  blocked: boolean
  // An event was left unacked because the caller deferred it.
  deferred: boolean
  // An injection rejected: its event stays for the next poll.
  failed: boolean
}

// The fence only protects the notice shape if the text cannot close it early.
// The tag is matched case-insensitively: a parser that accepts </ZuBug> would
// otherwise end the fence on a payload-controlled string.
export function escapeNoticeText(text: string): string {
  return text.replace(/<\/zubug/gi, (match) => `<\\/${match.slice(2)}`)
}

// Attribute values are flattened to one line and stripped of the characters
// that could end the tag or the attribute.
function attribute(text: string): string {
  return text.replace(/\s+/g, " ").trim().replace(/[<>"]/g, "'")
}

function nonEmptyText(value: unknown): string | undefined {
  if (typeof value !== "string") return undefined
  const trimmed = value.trim()
  return trimmed.length > 0 ? trimmed : undefined
}

function finiteNumber(value: unknown): number | undefined {
  return typeof value === "number" && Number.isFinite(value) ? value : undefined
}

function fence(attrs: Record<string, string>, lines: string[]): string {
  const head = Object.entries(attrs)
    .map(([key, value]) => ` ${key}="${attribute(value)}"`)
    .join("")
  return [`<zubug${head}>`, ...lines.map(escapeNoticeText), "</zubug>"].join("\n")
}

// The lease deadline is the live value; expires_in_seconds is computed when
// the event is enqueued and goes stale while it waits in the queue.
function secondsLeft(payload: Record<string, unknown>, now: number): number | undefined {
  const lease = payload.lease_until
  if (typeof lease === "string") {
    const at = Date.parse(lease)
    if (Number.isFinite(at)) return Math.round((at - now) / 1000)
  }
  return finiteNumber(payload.expires_in_seconds)
}

export function timeLeftText(seconds: number | undefined): string {
  if (seconds === undefined) return "claim expires soon"
  if (seconds <= 0) return "claim has expired"
  const minutes = Math.floor(seconds / 60)
  return minutes >= 1 ? `claim expires in ${minutes} min` : "claim expires in under a minute"
}

function claimNotice(payload: Record<string, unknown>, seq: number, now: number): Notice | undefined {
  const lane = nonEmptyText(payload.lane)
  if (!lane) return undefined
  return {
    text: fence({ event: "claim_expiring", lane }, [
      `Lane ${lane}: ${timeLeftText(secondsLeft(payload, now))}.`,
      `Renew with heartbeat_lane (zb lane heartbeat ${lane}), or release it (zb lane release ${lane}) if you are done.`,
    ]),
    description: `ZuBug: claim expiring on ${lane}`,
    metadata: { source: "zubug", kind: "claim_expiring", seq, lane },
  }
}

// A lane was assigned to this agent (a claim won, or a reassignment after
// expiry): wake it with the lane and the time left on the claim.
function assignmentNotice(payload: Record<string, unknown>, seq: number, now: number): Notice | undefined {
  const lane = nonEmptyText(payload.lane)
  if (!lane) return undefined
  return {
    text: fence({ event: "assignment", lane }, [
      `Lane ${lane} assigned to you: ${timeLeftText(secondsLeft(payload, now))}.`,
      `Start with get_record kind=lane (zb lane show ${lane}); renew with heartbeat_lane (zb lane heartbeat ${lane}).`,
    ]),
    description: `ZuBug: lane assigned: ${lane}`,
    metadata: { source: "zubug", kind: "assignment", seq, lane },
  }
}

const CONTROL_LINES = {
  pause: "ZuBug control: pause. Do not start new work; finish or hand off the current step.",
  resume: "ZuBug control: resume. Continue your work.",
  stop: "ZuBug control: stop. Stop working now and report where you stopped.",
} as const

export function normalizeAction(value: unknown): ControlAction | undefined {
  const action = nonEmptyText(value)?.toLowerCase().replaceAll("-", "_")
  switch (action) {
    case "pause":
    case "resume":
    case "stop":
    case "message":
    case "focus_lane":
      return action
    default:
      return undefined
  }
}

function controlNotice(payload: Record<string, unknown>, seq: number): Notice | undefined {
  const action = normalizeAction(payload.action)
  if (!action) return undefined
  const description = `ZuBug control: ${action}`
  const metadata = { source: "zubug", kind: "control", seq, action }
  if (action === "message") {
    // The server stores a web message as `text`; older events used `message`.
    const message = nonEmptyText(payload.text) ?? nonEmptyText(payload.message)
    if (!message) return undefined
    return { text: fence({ event: "control", action }, [message]), description, metadata }
  }
  if (action === "focus_lane") {
    const lane = nonEmptyText(payload.lane)
    if (!lane) return undefined
    return {
      text: fence({ event: "control", action, lane }, [`ZuBug control: focus on lane ${lane}.`]),
      description,
      metadata,
    }
  }
  return { text: fence({ event: "control", action }, [CONTROL_LINES[action]]), description, metadata, control: action }
}

// One event to one notice, or undefined when the event is malformed (no seq,
// no payload object, an unknown kind, a missing field for its kind).
export function formatNotice(raw: unknown, now: number = Date.now()): Notice | undefined {
  const record = asRecord(raw)
  const seq = finiteNumber(record?.seq)
  if (record === undefined || seq === undefined || seq < 0) return undefined
  const payload = asRecord(record.payload)
  if (!payload) return undefined
  if (record.kind === "claim_expiring") return claimNotice(payload, seq, now)
  if (record.kind === "assignment") return assignmentNotice(payload, seq, now)
  if (record.kind === "control") return controlNotice(payload, seq)
  return undefined
}

export function parseEventPage(raw: unknown): EventPage | undefined {
  const record = asRecord(raw)
  if (!record || !Array.isArray(record.events)) return undefined
  return {
    events: record.events,
    nextCursor: finiteNumber(record.next_cursor),
    latestCursor: finiteNumber(record.latest_cursor),
  }
}

export function markNotified(state: EventState, seq: number): void {
  state.notified.push(seq)
  if (state.notified.length > MAX_NOTIFIED) state.notified.splice(0, state.notified.length - MAX_NOTIFIED)
}

export interface ProcessOptions {
  state: EventState
  page: EventPage
  inject: (notice: Notice) => Promise<void>
  maxWakes?: number
  now?: number
  // Called after a control notice was injected successfully.
  onControl?: (action: ControlAction) => void
  // Called before injecting: true leaves this notice for a later poll (e.g.
  // an assignment while the agent is busy). Later events still run, but the
  // ack never passes the deferred one; it is retried on the next poll.
  defer?: (notice: Notice) => boolean
  // Awaited after each event, so the dedupe ring and the budget are durable
  // before the ack.
  onProgress?: () => Promise<void>
  log?: (message: string) => void
}

export async function processEventPage(options: ProcessOptions): Promise<ProcessResult> {
  const { state } = options
  const maxWakes = options.maxWakes ?? MAX_WAKES
  const now = options.now ?? Date.now()
  const log = options.log ?? ((): void => {})
  const result: ProcessResult = {
    handled: state.cursor ?? 0,
    injected: 0,
    blocked: false,
    deferred: false,
    failed: false,
  }
  // The lowest seq left for a later poll: the ack floor never passes it, so
  // the event is redelivered even when later events were handled.
  let deferredAt: number | undefined
  // The lowest seq left for a spent wake budget. Operator controls still run
  // past it (a resume must never be starved), but the ack never passes it.
  let blockedAt: number | undefined

  const handle = (seq: number): void => {
    let ceiling = seq
    if (deferredAt !== undefined) ceiling = Math.min(ceiling, deferredAt - 1)
    if (blockedAt !== undefined) ceiling = Math.min(ceiling, blockedAt - 1)
    if (ceiling > result.handled) result.handled = ceiling
  }

  for (const raw of options.page.events) {
    const seq = finiteNumber(asRecord(raw)?.seq)
    if (seq !== undefined && state.notified.includes(seq)) {
      handle(seq)
      continue
    }
    const notice = formatNotice(raw, now)
    if (!notice) {
      log(`ignoring a malformed agent event${seq === undefined ? "" : ` (seq ${seq})`}`)
      // A malformed event with a seq is skipped permanently; one without a
      // seq is covered by the page's next_cursor below.
      if (seq !== undefined) handle(seq)
      continue
    }
    if (options.defer?.(notice)) {
      result.deferred = true
      if (seq !== undefined) deferredAt = deferredAt === undefined ? seq : Math.min(deferredAt, seq)
      continue
    }
    // Operator controls (pause, resume, stop) are the escape hatch: a spent
    // wake budget must never starve a resume, or the gate they drive could
    // stay closed forever. Messages, focus_lane and assignments keep the
    // budget; a blocked event stays unacked and is scanned past, never acked.
    const operatorControl =
      notice.control === "pause" || notice.control === "resume" || notice.control === "stop"
    if (!operatorControl && state.wakes >= maxWakes) {
      result.blocked = true
      if (seq !== undefined) blockedAt = blockedAt === undefined ? seq : Math.min(blockedAt, seq)
      continue
    }
    try {
      await options.inject(notice)
    } catch (error) {
      log(`agent event injection failed${seq === undefined ? "" : ` (seq ${seq})`}: ${error instanceof Error ? error.message : String(error)}`)
      result.failed = true
      break
    }
    markNotified(state, seq)
    handle(seq)
    state.wakes += 1
    result.injected += 1
    if (notice.control) options.onControl?.(notice.control)
    await options.onProgress?.()
  }

  // A fully scanned page is handled up to its last seq even when its tail was
  // malformed: every event in it was seen.
  const next = options.page.nextCursor
  if (!result.blocked && !result.deferred && !result.failed && next !== undefined && next > result.handled) {
    result.handled = next
  }
  return result
}
