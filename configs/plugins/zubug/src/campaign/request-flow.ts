// Permissions, questions and needs-you requests: forwarding campaign sessions'
// asks to the server, applying decisions back, and keeping parked tasks blocked.
import { Buffer } from "node:buffer"
import { randomBytes } from "node:crypto"
import { asRecord } from "../json.js"
import type { FormDomainLike, PermissionDomainLike } from "../server.js"
import type { CampaignClient } from "./client.js"
import type { Answer, CheckIn, Decision } from "./protocol.js"
import type { Registry } from "./registry.js"
import {
  decisionMessage,
  formAnswer,
  formQuestions,
  permissionDetails,
  permissionSendProblem,
  questionListProblem,
  requestIdsProblem,
  redactDeep,
  redactSecrets,
  TEXT_LIMIT,
  type PermissionLike,
} from "./requests.js"
import type { CampaignRuntime } from "./runtime.js"
import type { CampaignSession, CampaignState, PendingRequest, RequestKind } from "./state.js"

const DEFAULT_TIMEOUT_MINUTES = 30
/** How often an open needs-you request extends its task's block. */
export const EXTEND_BLOCK_MS = 6 * 60 * 60 * 1000

export interface BoardActions {
  name(sessionID: string): Promise<string>
  blockTask(sessionID: string, task: string, detail: string): Promise<string>
  extendBlock(task: string, by?: string): Promise<boolean>
  unblockTask(task: string, by?: string): Promise<void>
  postTask(task: string, by: string | undefined, text: string): Promise<void>
  /** Reserves the pending claim a subagent call names, for a campaign slot. */
  reserveClaim(sessionID: string, input: unknown, callID: string): Promise<{ task: string; program?: string } | undefined>
  /** Drops a pending claim that never got a subagent, quietly. */
  releasePending(sessionID: string, task: string): Promise<void>
  /** Whether a session may be resumed now. */
  mayWake(sessionID: string): Promise<boolean>
  /** Consecutive wakes without work, and when the limit was reached. */
  idleWakes(sessionID: string): Promise<{ count: number; at?: number }>
  /** Records a campaign wake that resumed the session. */
  recordWake(sessionID: string): Promise<void>
  /** Ready tasks of the session's campaign. */
  readyCount(sessionID: string): Promise<number>
}

export interface RequestFlowDeps {
  state: CampaignState
  runtime: CampaignRuntime
  registry: Registry
  client: CampaignClient
  permission?: PermissionDomainLike
  form?: FormDomainLike
  machine: string
  now: () => number
  persist: () => Promise<void>
  log: (error: unknown) => void
  online: () => boolean
  board: () => BoardActions | undefined
  /** A campaign session whose campaign is no longer the current, running one. */
  over: (entry: CampaignSession) => boolean
}

const words = (error: unknown): string => (error instanceof Error ? error.message : String(error))

const notFoundText = (text: string): boolean => /PermissionNotFoundError|permission not found|not found|\b404\b/i.test(text)

/** Whether a host error says the permission request is already gone. */
const permissionNotFound = (error: unknown): boolean => {
  const seen = new Set<unknown>()
  const visit = (value: unknown, depth: number): boolean => {
    if (value === null || value === undefined || depth > 3) return false
    if (typeof value === "string") return notFoundText(value)
    if (typeof value !== "object" || seen.has(value)) return false
    seen.add(value)
    const record = value as Record<string, unknown>
    for (const key of ["status", "statusCode", "code"]) {
      const field = record[key]
      if (field === 404 || field === "404") return true
    }
    for (const key of ["name", "_tag", "type"]) {
      const field = record[key]
      if (typeof field === "string" && /PermissionNotFound|NotFound/i.test(field)) return true
    }
    if (typeof record.message === "string" && notFoundText(record.message)) return true
    for (const key of ["cause", "data", "body", "error", "response"]) {
      if (key in record && visit(record[key], depth + 1)) return true
    }
    return false
  }
  return visit(error, 0)
}

const listOf = (value: unknown): Record<string, unknown>[] => {
  const data = asRecord(value)?.data ?? value
  return Array.isArray(data) ? data.flatMap((one) => asRecord(one) ?? []) : []
}

const deadlineMs = (value: unknown): number | undefined => {
  if (typeof value !== "string" || value === "") return undefined
  const ms = Date.parse(value)
  return Number.isFinite(ms) ? ms : undefined
}

const ALLOWS = new Set(["approved_once", "approved_campaign", "answered", "done"])
const APPROVED = new Set(["approved_once", "approved_campaign"])

export function createRequestFlow(deps: RequestFlowDeps) {
  const { state, runtime, registry, client, now, persist, log } = deps
  const prefix = `r-${deps.machine}-`
  /** The check-in round a request was sent in, so an old open_requests list never drops a new ask. */
  let comm = 0
  const sentSeq = new Map<string, number>()
  const logged = new Set<string>()
  let timer: ReturnType<typeof setTimeout> | undefined
  const busy = new Set<Promise<unknown>>()
  const track = <T>(promise: Promise<T>): Promise<T> => {
    const guarded = promise.catch(() => undefined)
    busy.add(guarded)
    void guarded.then(() => busy.delete(guarded))
    return promise
  }
  type SendResult = { ok: boolean; reason?: string }
  type SendOutcome = { result: SendResult; refused?: string }
  /** Single-flight send per request id. */
  const sends = new Map<string, Promise<SendResult>>()
  /** The raw PUT of one request id while it is on the wire. */
  const puts = new Map<string, Promise<void>>()
  /** Single-flight withdrawal per request id. */
  const withdraws = new Map<string, Promise<void>>()
  /** Single-flight permission reply per session and request id. */
  const permissionReplyFlights = new Map<string, Promise<boolean>>()
  /** Permission asks already answered, or already gone, so never replied again. */
  const permissionSettled = new Set<string>()
  const rememberSettledPermission = (key: string): void => {
    permissionSettled.add(key)
    if (permissionSettled.size <= 4096) return
    const oldest = permissionSettled.values().next().value
    if (oldest !== undefined) permissionSettled.delete(oldest)
  }

  const permissionDetailsOf = (permission: PermissionLike) => {
    const source = asRecord(permission.source)
    const callID = typeof source?.id === "string" ? source.id : undefined
    const command = callID ? runtime.commands.get(callID) : undefined
    const input = callID ? runtime.inputs.get(callID) : undefined
    return permissionDetails(permission, {
      ...(command !== undefined ? { command } : {}),
      ...(input !== undefined ? { input } : {}),
    })
  }

  const pendingOf = (id: string): PendingRequest | undefined => state.pending[id]
  const pendingOfOpencode = (opencodeID: string, kinds: RequestKind[]): PendingRequest | undefined =>
    Object.values(state.pending).find(
      (one) => one.opencode === opencodeID && kinds.includes(one.kind) && !one.closing,
    )

  const requestIdFor = (opencodeID: string): string => `${prefix}${opencodeID}`
  const timeoutMs = (): number => {
    const minutes = state.campaign?.permission_timeout_minutes
    return (typeof minutes === "number" && Number.isFinite(minutes) && minutes > 0 ? minutes : DEFAULT_TIMEOUT_MINUTES) * 60_000
  }
  const localDeadline = (): number => now() + timeoutMs()
  const canAutoAccept = (): boolean => deps.online() && state.autoAccept === true

  const messageFor = (decision: Decision | undefined, fallback: string): string =>
    decisionMessage(decision ?? { id: "", outcome: "refused" }, fallback)

  const sayFailure = (id: string, what: string, error: unknown): void => {
    const key = `${id}:${what}`
    if (logged.has(key)) return
    logged.add(key)
    log(new Error(`${what}: ${words(error)}`))
  }

  const openPermission = async (sessionID: string, requestID: string): Promise<boolean | undefined> => {
    if (!deps.permission?.list) return undefined
    try {
      return listOf(await deps.permission.list({ sessionID })).some((one) => one.id === requestID)
    } catch {
      return undefined
    }
  }

  const openForm = async (sessionID: string, formID: string): Promise<boolean | undefined> => {
    if (!deps.form?.list) return undefined
    try {
      return listOf(await deps.form.list({ sessionID })).some((one) => one.id === formID)
    } catch {
      return undefined
    }
  }

  /** Applies a permission reply; `true` when applied or the ask is already gone. */
  const replyPermission = (
    sessionID: string,
    requestID: string,
    decision: "once" | "reject",
    message?: string,
  ): Promise<boolean> => {
    const key = `${sessionID}\u0000${requestID}`
    if (permissionSettled.has(key)) return Promise.resolve(true)
    const active = permissionReplyFlights.get(key)
    if (active) return active
    const task = (async (): Promise<boolean> => {
      try {
        if (!deps.permission?.reply) throw new Error("the host has no permission replies")
        await deps.permission.reply({
          sessionID,
          requestID,
          decision,
          ...(decision === "reject" ? { message: message && message.trim() !== "" ? message : "The request was refused." } : {}),
        })
        rememberSettledPermission(key)
        return true
      } catch (error) {
        if (permissionNotFound(error)) {
          rememberSettledPermission(key)
          return true
        }
        sayFailure(requestID, "campaign permission reply", error)
        const open = await openPermission(sessionID, requestID)
        if (open === false) rememberSettledPermission(key)
        return open === false
      }
    })()
    permissionReplyFlights.set(key, task)
    void task.then(() => {
      if (permissionReplyFlights.get(key) === task) permissionReplyFlights.delete(key)
    })
    return task
  }

  const replyForm = async (
    sessionID: string,
    formID: string,
    answer: Record<string, string | string[]>,
  ): Promise<boolean> => {
    try {
      if (!deps.form?.reply) throw new Error("the host has no form replies")
      await deps.form.reply({ sessionID, formID, answer })
      return true
    } catch (error) {
      sayFailure(formID, "campaign form reply", error)
      const open = await openForm(sessionID, formID)
      return open === false
    }
  }

  const cancelForm = async (sessionID: string, formID: string, message: string): Promise<boolean> => {
    try {
      if (!deps.form?.cancel) throw new Error("the host has no form cancels")
      await deps.form.cancel({
        sessionID,
        formID,
        message: message.trim() !== "" ? message : "The question was cancelled.",
      })
      return true
    } catch (error) {
      sayFailure(formID, "campaign form cancel", error)
      const open = await openForm(sessionID, formID)
      return open === false
    }
  }

  const dropPending = async (id: string): Promise<void> => {
    delete state.pending[id]
    sentSeq.delete(id)
    await persist()
  }

  /**
   * Marks a pending request closing and withdraws it on the server. A DELETE
   * waits for any PUT of the same id to settle, and a failed DELETE stays
   * closing so the next tick retries it.
   */
  const closeServerRequest = (pending: PendingRequest): Promise<void> => {
    const active = withdraws.get(pending.id)
    if (active) return active
    const task = (async () => {
      try {
        if (state.pending[pending.id] !== pending) return
        if (!pending.sent && !pending.attempted && !puts.has(pending.id)) {
          await dropPending(pending.id)
          return
        }
        pending.closing = true
        await persist()
        for (;;) {
          const inFlight = puts.get(pending.id)
          if (!inFlight) break
          await inFlight.catch(() => undefined)
        }
        if (state.pending[pending.id] !== pending) return
        try {
          await track(client.deleteRequest(pending.id))
        } catch (error) {
          const badId = /HTTP 400/.test(words(error))
          if (!badId) {
            sayFailure(pending.id, "campaign request withdraw", error)
            return
          }
        }
        await dropPending(pending.id)
      } finally {
        withdraws.delete(pending.id)
      }
    })()
    withdraws.set(pending.id, task)
    return task
  }

  const refuseLocally = async (pending: PendingRequest, message: string): Promise<boolean> => {
    const opencode = pending.opencode
    if (!opencode) {
      await closeServerRequest(pending)
      return true
    }
    const done =
      pending.kind === "permission"
        ? await replyPermission(pending.session, opencode, "reject", message)
        : await cancelForm(pending.session, opencode, message)
    if (!done) return false
    await closeServerRequest(pending)
    return true
  }

  const attemptSend = async (pending: PendingRequest): Promise<SendOutcome> => {
    if (state.pending[pending.id] !== pending || pending.closing) {
      return { result: { ok: false, reason: "the request was withdrawn before it was sent" } }
    }
    const base = {
      campaign: pending.campaign,
      machine: deps.machine,
      boot_id: runtime.bootID,
      session: pending.session,
    }
    const body =
      pending.kind === "permission"
        ? { ...base, kind: "permission", tool: pending.tool ?? "unknown", target: pending.target ?? "", detail: pending.detail ?? "" }
        : pending.kind === "question"
          ? { ...base, kind: "question", questions: pending.questions ?? [] }
          : {
              ...base,
              kind: "needs_you",
              detail: pending.detail ?? "",
              ...(pending.task ? { task: pending.task } : {}),
            }
    const idsProblem = requestIdsProblem({
      id: pending.id,
      campaign: pending.campaign,
      machine: deps.machine,
      bootId: runtime.bootID,
      session: pending.session,
      kind: pending.kind,
    })
    const problem =
      idsProblem ??
      (pending.kind === "permission"
        ? permissionSendProblem({
            id: pending.id,
            campaign: pending.campaign,
            machine: deps.machine,
            bootId: runtime.bootID,
            session: pending.session,
            kind: "permission",
            tool: pending.tool ?? "unknown",
            target: pending.target ?? "",
          })
        : pending.kind === "question"
          ? questionListProblem(pending.questions ?? [])
          : (pending.detail ?? "").trim() === ""
            ? "detail must not be empty."
            : pending.task && Buffer.byteLength(pending.task, "utf8") > TEXT_LIMIT
              ? `the task is too long for the server (max ${TEXT_LIMIT / 1024} KiB).`
              : undefined)
    if (problem) {
      const subject =
        pending.kind === "permission"
          ? "The permission request"
          : pending.kind === "question"
            ? "The question"
            : "The needs-you request"
      const message = `${subject} cannot be sent: ${problem}`
      if (pending.kind !== "needs_you") {
        pending.refused = message
        await persist()
        return { result: { ok: false, reason: message }, refused: message }
      }
      return { result: { ok: false, reason: message } }
    }
    const seq = ++comm
    pending.attempted = true
    await persist()
    if (pending.closing || state.pending[pending.id] !== pending) {
      return { result: { ok: false, reason: "the request was withdrawn before it was sent" } }
    }
    let release!: () => void
    const fence = new Promise<void>((resolve) => {
      release = resolve
    })
    puts.set(pending.id, fence)
    try {
      const answer = await track(client.putRequest(pending.id, body))
      pending.sent = true
      pending.sentAt = now()
      sentSeq.set(pending.id, seq)
      if (pending.kind === "permission") {
        if (typeof answer?.tool === "string") pending.tool = answer.tool
        pending.target = typeof answer?.target === "string" ? answer.target : redactSecrets(pending.target ?? "")
        pending.detail = typeof answer?.detail === "string" ? answer.detail : redactSecrets(pending.detail ?? "")
        const serverDeadline = deadlineMs(answer?.deadline)
        if (serverDeadline !== undefined) pending.deadline = serverDeadline
      } else if (pending.kind === "question") {
        if (Array.isArray(answer?.questions))
          pending.questions = answer.questions.flatMap((one) => asRecord(one) ?? [])
        else pending.questions = redactDeep(pending.questions ?? []) as Array<Record<string, unknown>>
        const serverDeadline = deadlineMs(answer?.deadline)
        if (serverDeadline !== undefined) pending.deadline = serverDeadline
      } else {
        pending.detail = typeof answer?.detail === "string" ? answer.detail : redactSecrets(pending.detail ?? "")
      }
      await persist()
      return { result: { ok: true } }
    } catch (error) {
      const status = /HTTP (\d{3})/.exec(words(error))?.[1]
      const permanent = status !== undefined && ["400", "403", "404", "409"].includes(status)
      const reason = words(error)
      if (permanent) {
        const message = `The ZuBug server refused the request (${reason}).`
        pending.refused = message
        await persist()
        return { result: { ok: false, reason: message }, refused: message }
      }
      sayFailure(pending.id, "campaign request", error)
      return { result: { ok: false, reason } }
    } finally {
      puts.delete(pending.id)
      release()
    }
  }

  const sendPending = (pending: PendingRequest): Promise<SendResult> => {
    const active = sends.get(pending.id)
    if (active) return active
    const task = (async (): Promise<SendResult> => {
      try {
        let outcome: SendOutcome
        try {
          outcome = await attemptSend(pending)
        } catch (error) {
          sayFailure(pending.id, "campaign request", error)
          return { ok: false, reason: words(error) }
        }
        if (state.pending[pending.id] !== pending || pending.closing) return outcome.result
        if (outcome.refused && (await refuseLocally(pending, outcome.refused))) await persist()
        return outcome.result
      } finally {
        sends.delete(pending.id)
      }
    })()
    sends.set(pending.id, task)
    return task
  }

  const trackPermission = async (raw: unknown): Promise<void> => {
    const permission = asRecord(raw) as PermissionLike | undefined
    if (!permission || typeof permission.id !== "string" || !permission.id) return
    const sessionID = typeof permission.sessionID === "string" ? permission.sessionID : ""
    if (!sessionID) return
    const entry = await registry.resolve(sessionID)
    if (!entry) return
    if (pendingOfOpencode(permission.id, ["permission"])) return
    if (deps.over(entry)) {
      await replyPermission(sessionID, permission.id, "reject", `The campaign ${entry.campaign} is over.`)
      return
    }
    const details = permissionDetailsOf(permission)
    if (canAutoAccept()) {
      if (await replyPermission(sessionID, permission.id, "once")) return
      // A failed reply falls back to asking the server, never to "always".
    }
    const id = requestIdFor(permission.id)
    if (state.pending[id]) return
    const problem = permissionSendProblem({
      id,
      campaign: entry.campaign,
      machine: deps.machine,
      bootId: runtime.bootID,
      session: sessionID,
      kind: "permission",
      tool: details.tool,
      target: details.target,
    })
    if (problem) {
      await replyPermission(sessionID, permission.id, "reject", `The permission request cannot be sent: ${problem}`)
      return
    }
    const pending: PendingRequest = {
      id,
      kind: "permission",
      campaign: entry.campaign,
      session: sessionID,
      opencode: permission.id,
      tool: details.tool,
      target: details.target,
      detail: details.detail,
      sent: false,
      created: now(),
      deadline: localDeadline(),
    }
    state.pending[id] = pending
    await persist()
    if (deps.online()) await sendPending(pending)
  }

  const trackForm = async (raw: unknown): Promise<void> => {
    const form = asRecord(raw)
    if (!form || typeof form.id !== "string" || !form.id) return
    const metadata = asRecord(form.metadata)
    if (metadata?.kind !== "question") return
    const sessionID = typeof form.sessionID === "string" ? form.sessionID : ""
    if (!sessionID) return
    const entry = await registry.resolve(sessionID)
    if (!entry) return
    if (pendingOfOpencode(form.id, ["question"])) return
    if (deps.over(entry)) {
      await cancelForm(sessionID, form.id, `The campaign ${entry.campaign} is over.`)
      return
    }
    const id = requestIdFor(form.id)
    if (state.pending[id]) return
    const idsProblem = requestIdsProblem({
      id,
      campaign: entry.campaign,
      machine: deps.machine,
      bootId: runtime.bootID,
      session: sessionID,
      kind: "question",
    })
    if (idsProblem) {
      await cancelForm(sessionID, form.id, `The question cannot be sent: ${idsProblem}`)
      return
    }
    const mapped = formQuestions(form)
    if (mapped.problem) {
      await cancelForm(sessionID, form.id, `The question cannot be sent: ${mapped.problem}`)
      return
    }
    if (mapped.keys.length === 0) {
      await cancelForm(sessionID, form.id, "The question had no fields to answer.")
      return
    }
    const pending: PendingRequest = {
      id,
      kind: "question",
      campaign: entry.campaign,
      session: sessionID,
      opencode: form.id,
      questions: mapped.questions,
      keys: mapped.keys,
      multiple: mapped.multiple,
      sent: false,
      created: now(),
      deadline: localDeadline(),
    }
    state.pending[id] = pending
    await persist()
    if (deps.online()) await sendPending(pending)
  }

  const answeredInOpenCode = async (opencodeID: string, kinds: RequestKind[]): Promise<void> => {
    for (const pending of Object.values(state.pending)) {
      if (pending.opencode !== opencodeID || !kinds.includes(pending.kind)) continue
      await closeServerRequest(pending)
    }
  }

  const observe = async (type: string, data: Record<string, unknown>): Promise<void> => {
    if (type === "permission.asked") {
      await trackPermission(asRecord(data.permission) ?? data)
      return
    }
    if (type === "permission.replied") {
      const id = typeof data.requestID === "string" ? data.requestID : typeof data.id === "string" ? data.id : undefined
      if (id) await answeredInOpenCode(id, ["permission"])
      return
    }
    if (type === "form.created") {
      await trackForm(asRecord(data.form) ?? data)
      return
    }
    if (type === "form.replied" || type === "form.cancelled") {
      const id = typeof data.id === "string" ? data.id : typeof data.formID === "string" ? data.formID : undefined
      if (id) await answeredInOpenCode(id, ["question"])
    }
  }

  const sessionDeleted = async (sessionID: string): Promise<void> => {
    for (const pending of Object.values(state.pending)) {
      if (pending.session !== sessionID) continue
      if (pending.kind !== "permission" && pending.kind !== "question") continue
      await closeServerRequest(pending)
    }
  }

  /** A campaign session with no current root record, or one no longer known. */
  const rootless = (sessionID: string, campaignID: string): boolean => {
    const entry = state.sessions[sessionID]
    if (!entry) return true
    if (entry.role === "member") return false
    // A live root re-bound to this campaign from an older one is still its session.
    if (!entry.over && !entry.stopped && !entry.ended) return false
    return !Object.values(state.roots[campaignID] ?? {}).some((root) => root.id === sessionID)
  }

  /** Withdraws pending permission and question requests of rootless campaign sessions. */
  const withdrawRootless = async (): Promise<void> => {
    const campaignID = state.campaign?.id
    if (!campaignID) return
    for (const pending of Object.values(state.pending)) {
      if (pending.kind !== "permission" && pending.kind !== "question") continue
      if (pending.campaign !== campaignID || !rootless(pending.session, campaignID)) continue
      try {
        await closeServerRequest(pending)
      } catch (error) {
        // One failed withdrawal must not leave the rest pending.
        sayFailure(pending.id, "campaign request withdraw", error)
      }
    }
  }

  /** Finds an OpenCode ask for a decision whose local pending entry is missing. */
  const findOpenAsk = async (
    kind: "permission" | "question",
    opencodeID: string,
  ): Promise<{ pending?: PendingRequest; gone: boolean }> => {
    if (kind === "permission" && !deps.permission?.list) return { gone: false }
    if (kind === "question" && !deps.form?.list) return { gone: false }
    const sessions = Object.keys(state.sessions)
    if (sessions.length === 0) return { gone: false }
    let failed = false
    let listed = 0
    for (const sessionID of sessions) {
      if (kind === "permission") {
        let items: Record<string, unknown>[]
        try {
          items = listOf(await deps.permission!.list!({ sessionID }))
          listed += 1
        } catch {
          failed = true
          continue
        }
        const item = items.find((one) => one.id === opencodeID)
        if (!item) continue
        const permission = { ...item, sessionID } as PermissionLike
        const details = permissionDetailsOf(permission)
        return {
          pending: {
            id: requestIdFor(opencodeID),
            kind: "permission",
            campaign: state.campaign?.id ?? "",
            session: sessionID,
            opencode: opencodeID,
            tool: details.tool,
            target: details.target,
            detail: details.detail,
            sent: true,
            created: now(),
            deadline: localDeadline(),
          },
          gone: false,
        }
      }
      let items: Record<string, unknown>[]
      try {
        items = listOf(await deps.form!.list!({ sessionID }))
        listed += 1
      } catch {
        failed = true
        continue
      }
      const form = items.find((one) => one.id === opencodeID)
      if (!form) continue
      const mapped = formQuestions({ ...form, sessionID })
      return {
        pending: {
          id: requestIdFor(opencodeID),
          kind: "question",
          campaign: state.campaign?.id ?? "",
          session: sessionID,
          opencode: opencodeID,
          questions: mapped.questions,
          keys: mapped.keys,
          multiple: mapped.multiple,
          sent: true,
          created: now(),
          deadline: localDeadline(),
        },
        gone: false,
      }
    }
    return { gone: !failed && listed > 0 }
  }

  const finishDecision = async (pending: PendingRequest | undefined, decision: Decision): Promise<void> => {
    if (pending) await dropPending(pending.id)
    if (!state.applied.includes(decision.id)) state.applied.push(decision.id)
    await persist()
  }

  const applyNeedsYou = async (pending: PendingRequest | undefined, decision: Decision): Promise<void> => {
    const board = deps.board()
    const task = decision.task ?? pending?.task
    const by = pending?.by
    const message = typeof decision.message === "string" ? redactSecrets(decision.message) : ""
    if (decision.outcome === "done") {
      if (task && board) {
        try {
          await board.unblockTask(task, by)
          if (message.trim() !== "") await board.postTask(task, by, message)
        } catch (error) {
          sayFailure(decision.id, "campaign needs-you done", error)
          return
        }
      }
    } else if (task && board && message.trim() !== "") {
      try {
        await board.postTask(task, by, message)
      } catch (error) {
        sayFailure(decision.id, "campaign needs-you message", error)
        return
      }
    }
    await finishDecision(pending, decision)
  }

  const applyDecision = async (decision: Decision): Promise<void> => {
    if (state.applied.includes(decision.id)) return
    let pending = pendingOf(decision.id)
    const suffix = decision.id.startsWith(prefix) ? decision.id.slice(prefix.length) : undefined
    if (!pending && suffix !== undefined && suffix.startsWith("ny_")) {
      await applyNeedsYou(undefined, decision)
      return
    }
    if (!pending && decision.task !== undefined && suffix === undefined) {
      await applyNeedsYou(undefined, decision)
      return
    }
    let lookupFailed = false
    if (!pending && suffix !== undefined) {
      const kinds: Array<"permission" | "question"> =
        suffix.startsWith("frm_") || decision.outcome === "answered"
          ? ["question"]
          : suffix.startsWith("per_") || APPROVED.has(decision.outcome) || decision.outcome === "refused_with_other"
            ? ["permission"]
            : ["permission", "question"]
      for (const kind of kinds) {
        const found = await findOpenAsk(kind, suffix)
        if (found.pending) {
          pending = found.pending
          break
        }
        if (!found.gone) lookupFailed = true
      }
    }
    if (!pending) {
      if (lookupFailed) return
      // Nothing is open here any more: record it so the server stops repeating it.
      if (!state.applied.includes(decision.id)) state.applied.push(decision.id)
      await persist()
      return
    }
    if (pending.kind === "needs_you") {
      await applyNeedsYou(pending, decision)
      return
    }

    const opencode = pending.opencode ?? suffix
    if (pending.kind === "permission") {
      if (!opencode) {
        await finishDecision(pending, decision)
        return
      }
      if (APPROVED.has(decision.outcome)) {
        // Never "always": approve this one ask only.
        if (await replyPermission(pending.session, opencode, "once")) await finishDecision(pending, decision)
        return
      }
      const fallback =
        decision.outcome === "expired"
          ? "The permission request timed out without an answer."
          : decision.outcome === "refused_with_other"
            ? "Another permission request in this session was refused."
            : "The permission request was refused."
      if (await replyPermission(pending.session, opencode, "reject", messageFor(decision, fallback)))
        await finishDecision(pending, decision)
      return
    }

    if (!opencode) {
      await finishDecision(pending, decision)
      return
    }
    if (decision.outcome === "answered") {
      const answer = formAnswer(pending, decision)
      if (!answer) {
        await cancelForm(pending.session, opencode, "The answer could not be applied.")
        await finishDecision(pending, decision)
        return
      }
      if (await replyForm(pending.session, opencode, answer)) await finishDecision(pending, decision)
      return
    }
    const fallback = decision.outcome === "expired" ? "The question timed out without an answer." : "The question was refused."
    if (await cancelForm(pending.session, opencode, messageFor(decision, fallback)))
      await finishDecision(pending, decision)
  }

  const afterAnswer = async (answer: Answer, _sent: CheckIn, mark: number): Promise<void> => {
    const decisions = [...answer.decisions].sort(
      (a, b) => Number(ALLOWS.has(b.outcome)) - Number(ALLOWS.has(a.outcome)),
    )
    for (const decision of decisions) await applyDecision(decision)

    // Pending requests the server lists keep their parked tasks known after a restart.
    const open = new Map(answer.openRequests.map((one) => [one.id, one]))
    for (const one of answer.openRequests) {
      if (state.applied.includes(one.id)) continue
      const existing = state.pending[one.id]
      if (one.kind === "needs_you") {
        if (!existing) {
          state.pending[one.id] = {
            id: one.id,
            kind: "needs_you",
            campaign: state.campaign?.id ?? "",
            session: "",
            ...(one.task ? { task: one.task } : {}),
            sent: true,
            // Unknown age: extend its block on the first round.
            created: 0,
          }
          await persist()
        } else if (one.task && existing.task !== one.task) {
          existing.task = one.task
          await persist()
        }
      } else if (existing && !existing.sent) {
        // The server already holds it even though our PUT response was lost.
        existing.sent = true
        existing.sentAt = now()
        await persist()
      }
    }
    for (const pending of Object.values(state.pending)) {
      if (pending.kind !== "needs_you" || !pending.sent || pending.closing) continue
      if (open.has(pending.id)) continue
      const issued = sentSeq.get(pending.id)
      if (issued !== undefined && issued > mark) continue
      // Stale on campaign end, withdrawn, or already decided: stop extending its block.
      await dropPending(pending.id)
    }
  }

  /** Rejects/cancels permissions and questions whose campaign has ended or been replaced. */
  const closeOverCampaign = async (): Promise<void> => {
    for (const pending of Object.values(state.pending)) {
      if (pending.kind !== "permission" && pending.kind !== "question") continue
      const entry = state.sessions[pending.session]
      const campaignOver =
        !state.campaign || state.campaign.status === "ended" || pending.campaign !== state.campaign.id
      if (!campaignOver && (!entry || !deps.over(entry))) continue
      await refuseLocally(
        pending,
        `The campaign ${pending.campaign} is over; the request is no longer open.`,
      )
    }
  }

  const expireDue = async (): Promise<void> => {
    const at = now()
    for (const pending of Object.values(state.pending)) {
      if (pending.kind !== "permission" && pending.kind !== "question") continue
      if (pending.closing || pending.deadline === undefined || at < pending.deadline) continue
      const message =
        pending.refused ??
        (pending.kind === "permission"
          ? "The permission request timed out without an answer."
          : "The question timed out without an answer.")
      await refuseLocally(pending, message)
    }
  }

  const reconcileOpenCode = async (): Promise<void> => {
    for (const pending of Object.values(state.pending)) {
      if (pending.closing) await closeServerRequest(pending)
    }
    const sessions = new Set(
      Object.values(state.pending)
        .filter((one) => (one.kind === "permission" || one.kind === "question") && !one.closing)
        .map((one) => one.session),
    )
    for (const sessionID of sessions) {
      const wanted = Object.values(state.pending).filter(
        (one) => one.session === sessionID && (one.kind === "permission" || one.kind === "question") && !one.closing,
      )
      if (wanted.some((one) => one.kind === "permission") && deps.permission?.list) {
        let ids: Set<string> | undefined
        try {
          ids = new Set(listOf(await deps.permission.list({ sessionID })).map((one) => String(one.id ?? "")))
        } catch {
          ids = undefined
        }
        if (ids) {
          for (const pending of wanted) {
            if (pending.kind !== "permission" || !pending.opencode) continue
            if (!ids.has(pending.opencode)) await closeServerRequest(pending)
          }
        }
      }
      if (wanted.some((one) => one.kind === "question") && deps.form?.list) {
        let ids: Set<string> | undefined
        try {
          ids = new Set(listOf(await deps.form.list({ sessionID })).map((one) => String(one.id ?? "")))
        } catch {
          ids = undefined
        }
        if (ids) {
          for (const pending of wanted) {
            if (pending.kind !== "question" || !pending.opencode) continue
            if (!ids.has(pending.opencode)) await closeServerRequest(pending)
          }
        }
      }
    }
  }

  const flush = async (): Promise<void> => {
    for (const pending of Object.values(state.pending)) {
      if (pending.closing) continue
      if (pending.kind !== "permission" && pending.kind !== "question") continue
      if (pending.refused) {
        if (await refuseLocally(pending, pending.refused)) await persist()
        continue
      }
      if (!deps.online() || pending.sent) continue
      await sendPending(pending)
    }
  }

  const extendBlocks = async (): Promise<void> => {
    const board = deps.board()
    if (!board) return
    const at = now()
    for (const pending of Object.values(state.pending)) {
      if (pending.kind !== "needs_you" || pending.closing || !pending.task) continue
      if (at - (pending.extendedAt ?? pending.created) < EXTEND_BLOCK_MS) continue
      try {
        const extended = await board.extendBlock(pending.task, pending.by)
        if (!extended) {
          if (!pending.session) {
            // Restored from open_requests without a session: never block as an empty one.
            pending.extendedAt = at
            await persist()
            continue
          }
          const name = await board.blockTask(pending.session, pending.task, pending.detail ?? "Needs you.")
          pending.by = name
        } else if (pending.by === undefined && pending.session) {
          pending.by = await board.name(pending.session).catch(() => undefined)
        }
        pending.extendedAt = at
        await persist()
      } catch (error) {
        sayFailure(pending.id, "campaign needs-you extend", error)
      }
    }
  }

  const schedule = (): void => {
    if (timer !== undefined) clearTimeout(timer)
    timer = undefined
    const at = now()
    let earliest: number | undefined
    for (const pending of Object.values(state.pending)) {
      if (pending.kind !== "permission" && pending.kind !== "question") continue
      if (pending.closing || pending.deadline === undefined) continue
      earliest = earliest === undefined ? pending.deadline : Math.min(earliest, pending.deadline)
    }
    if (earliest === undefined) return
    const delay = Math.max(1_000, earliest - at)
    timer = setTimeout(() => {
      timer = undefined
      void track(
        (async () => {
          await expireDue()
          await reconcileOpenCode()
          await flush()
          await extendBlocks()
          await persist()
          schedule()
        })().catch((error) => log(error)),
      )
    }, delay)
    timer.unref?.()
  }

  const scan = async (): Promise<void> => {
    const sessions = Object.keys(state.sessions)
    const listedPermissions = new Map<string, Set<string>>()
    const listedForms = new Map<string, Set<string>>()
    for (const sessionID of sessions) {
      if (deps.permission?.list) {
        try {
          const items = listOf(await deps.permission.list({ sessionID }))
          listedPermissions.set(sessionID, new Set(items.map((one) => String(one.id ?? ""))))
          for (const item of items) await trackPermission({ ...item, sessionID: item.sessionID ?? sessionID })
        } catch (error) {
          sayFailure(sessionID, "campaign permission list", error)
        }
      }
      if (deps.form?.list) {
        try {
          const items = listOf(await deps.form.list({ sessionID }))
          listedForms.set(sessionID, new Set(items.map((one) => String(one.id ?? ""))))
          for (const item of items) await trackForm({ ...item, sessionID: item.sessionID ?? sessionID })
        } catch (error) {
          sayFailure(sessionID, "campaign form list", error)
        }
      }
    }
    for (const pending of Object.values(state.pending)) {
      if (pending.kind === "permission" && pending.opencode) {
        const ids = listedPermissions.get(pending.session)
        if (ids && !pending.closing && !ids.has(pending.opencode)) await closeServerRequest(pending)
      }
      if (pending.kind === "question" && pending.opencode) {
        const ids = listedForms.get(pending.session)
        if (ids && !pending.closing && !ids.has(pending.opencode)) await closeServerRequest(pending)
      }
    }
  }

  const tick = async (): Promise<void> => {
    await closeOverCampaign()
    await expireDue()
    await reconcileOpenCode()
    await flush()
    await extendBlocks()
    await persist()
    schedule()
  }

  /** Whether a live campaign session has a permission, question or needs-you request open. */
  const isWaiting = async (sessionID: string): Promise<boolean> => {
    if (!state.sessions[sessionID]) return false
    return Object.values(state.pending).some(
      (one) =>
        one.session === sessionID &&
        !one.closing &&
        (one.kind === "permission" || one.kind === "question" || one.kind === "needs_you"),
    )
  }

  const needsYou = async (sessionID: string, input: unknown): Promise<{ content: string; title: string }> => {
    const entry = await registry.resolve(sessionID)
    if (!entry) throw new Error("ZuBug campaign: zubug_needs_you is only for campaign sessions.")
    if (deps.over(entry) || !state.campaign || state.campaign.id !== entry.campaign)
      throw new Error("ZuBug campaign: the campaign is over, so nothing is filed.")
    if (!deps.online()) throw new Error("ZuBug campaign: the server is unreachable or this machine is not synced, so nothing is filed.")
    const args = asRecord(input)
    const rawDetail = typeof args?.detail === "string" ? args.detail.trim() : ""
    if (!rawDetail) throw new Error("ZuBug campaign: detail is required: what only the operator can do.")
    const detail = rawDetail
    const rawTask = typeof args?.task === "string" ? args.task.trim() : typeof args?.task === "number" ? String(args.task) : ""
    const task = rawTask === "" ? undefined : rawTask
    if (task && Buffer.byteLength(task, "utf8") > TEXT_LIMIT)
      throw new Error(`ZuBug campaign: the task is too long for the server (max ${TEXT_LIMIT / 1024} KiB).`)
    const board = deps.board()
    if (task && !board) throw new Error("ZuBug campaign: the board is unavailable, so task #" + task + " cannot be parked.")
    let id = ""
    for (;;) {
      id = `${prefix}ny_${randomBytes(8).toString("hex")}`
      if (!state.pending[id]) break
    }
    const idsProblem = requestIdsProblem({
      id,
      campaign: entry.campaign,
      machine: deps.machine,
      bootId: runtime.bootID,
      session: sessionID,
      kind: "needs_you",
    })
    if (idsProblem) throw new Error(`ZuBug campaign: the needs-you request cannot be filed: ${idsProblem}`)
    const pending: PendingRequest = {
      id,
      kind: "needs_you",
      campaign: entry.campaign,
      session: sessionID,
      detail,
      ...(task ? { task } : {}),
      sent: false,
      created: now(),
    }
    state.pending[id] = pending
    await persist()
    const sent = await sendPending(pending)
    if (!sent.ok || pending.closing || state.pending[id] !== pending) {
      if (state.pending[id] === pending) await closeServerRequest(pending)
      throw new Error(`ZuBug campaign: the needs-you request could not be filed: ${sent.reason ?? "the request was withdrawn"}`)
    }
    if (task && board) {
      try {
        // The server has masked the detail it stored; the board gets the masked copy too.
        pending.by = await board.blockTask(sessionID, task, redactSecrets(pending.detail ?? detail))
        pending.extendedAt = now()
        await persist()
      } catch (error) {
        await closeServerRequest(pending)
        throw new Error(`ZuBug campaign: task #${task} could not be parked: ${words(error)}`)
      }
    }
    const parked = task ? ` Task #${task} is parked.` : ""
    return {
      content: `Needs-you request ${id} filed.${parked} Do not wait for the operator: take other work, or end your turn. The task opens again when they answer, and their message is in its thread.`,
      title: "ZuBug needs you",
    }
  }

  return {
    observe,
    sessionDeleted,
    withdrawRootless,
    scan,
    afterAnswer,
    tick,
    needsYou,
    isWaiting,
    mark: (): number => ++comm,
    settled: async (): Promise<void> => {
      while (busy.size > 0) await Promise.all([...busy])
    },
    closed: (): boolean => timer === undefined,
    close(): void {
      if (timer !== undefined) clearTimeout(timer)
      timer = undefined
    },
  }
}

export type RequestFlow = ReturnType<typeof createRequestFlow>
