// Addressed agent events: the poll side of the server->agent channel. Each
// event becomes one fenced, body-free notice; a wake budget bounds how many
// notices may wake the agent between two user prompts; a bounded ring of seqs
// keeps a redelivery from being injected twice; and the cursor only moves past
// what was handled, so an event left unacked comes back on a later poll.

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

export type ControlAction = "pause" | "resume" | "stop" | "message"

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
  return { text: fence({ event: "control", action }, [CONTROL_LINES[action]]), description, metadata, control: action }
}

/** An event about a lane, which gets no notice. */
export function isLaneEvent(raw: unknown): boolean {
  const record = asRecord(raw)
  if (record?.kind === "claim_expiring" || record?.kind === "assignment") return true
  const action = nonEmptyText(asRecord(record?.payload)?.action)?.toLowerCase().replaceAll("-", "_")
  return record?.kind === "control" && action === "focus_lane"
}

// One control event to one notice, or undefined when the event is another kind
// or malformed (no seq, no payload object, a missing field for its action).
export function formatNotice(raw: unknown): Notice | undefined {
  const record = asRecord(raw)
  const seq = finiteNumber(record?.seq)
  if (record === undefined || seq === undefined || seq < 0 || record.kind !== "control") return undefined
  const payload = asRecord(record.payload)
  return payload ? controlNotice(payload, seq) : undefined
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
  // Called after a control notice was injected successfully.
  onControl?: (action: ControlAction) => void
  // Awaited after each event, so the dedupe ring and the budget are durable
  // before the ack.
  onProgress?: () => Promise<void>
  log?: (message: string) => void
}

export async function processEventPage(options: ProcessOptions): Promise<ProcessResult> {
  const { state } = options
  const maxWakes = options.maxWakes ?? MAX_WAKES
  const log = options.log ?? ((): void => {})
  const result: ProcessResult = {
    handled: state.cursor ?? 0,
    injected: 0,
    blocked: false,
    failed: false,
  }
  // The lowest seq left for a spent wake budget. Operator controls still run
  // past it (a resume must never be starved), but the ack never passes it.
  let blockedAt: number | undefined

  const handle = (seq: number): void => {
    const ceiling = blockedAt === undefined ? seq : Math.min(seq, blockedAt - 1)
    if (ceiling > result.handled) result.handled = ceiling
  }

  for (const raw of options.page.events) {
    const seq = finiteNumber(asRecord(raw)?.seq)
    if (seq !== undefined && state.notified.includes(seq)) {
      handle(seq)
      continue
    }
    // A server that still has lanes queues these. Nothing here uses lanes.
    if (isLaneEvent(raw)) {
      if (seq !== undefined) handle(seq)
      continue
    }
    const notice = formatNotice(raw)
    if (!notice) {
      log(`ignoring a malformed agent event${seq === undefined ? "" : ` (seq ${seq})`}`)
      // A malformed event with a seq is skipped permanently; one without a
      // seq is covered by the page's next_cursor below.
      if (seq !== undefined) handle(seq)
      continue
    }
    // Operator controls (pause, resume, stop) are the escape hatch: a spent
    // wake budget must never starve a resume, or the gate they drive could
    // stay closed forever. Messages keep the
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
  if (!result.blocked && !result.failed && next !== undefined && next > result.handled) {
    result.handled = next
  }
  return result
}
