// The wire shapes of requests and the rules for what goes on the page.
import { Buffer } from "node:buffer"
import { asRecord } from "../json.js"
import type { Decision } from "./protocol.js"
import type { PendingRequest } from "./state.js"

export const ID_LIMIT = 1024
export const MAX_LIST_ITEMS = 4096
export const TEXT_LIMIT = 16 * 1024
export const MAX_QUESTIONS = 64
export const MAX_OPTIONS = 256

const bytes = (text: string): number => Buffer.byteLength(text, "utf8")
const limitLabel = (limit: number): string => (limit % 1024 === 0 ? `${limit / 1024} KiB` : `${limit} bytes`)
const tooLong = (label: string, text: string, limit: number): string | undefined =>
  bytes(text) > limit ? `${label} is too long for the server (max ${limitLabel(limit)}).` : undefined

/** Whether a check-in list entry fits the server's 1 KiB id cap. */
export const fitsId = (text: string): boolean => bytes(text) <= ID_LIMIT

export interface RequestIds {
  id: string
  campaign: string
  machine: string
  bootId: string
  session: string
  kind: string
}

/** Why the server's id limits refuse this request body, if they do. */
export function requestIdsProblem(ids: RequestIds): string | undefined {
  for (const [label, value] of [
    ["campaign", ids.campaign],
    ["machine", ids.machine],
    ["boot_id", ids.bootId],
    ["session", ids.session],
    ["kind", ids.kind],
    ["request id", ids.id],
  ] as const) {
    if (value.trim() === "") return `${label} is required.`
    const problem = tooLong(label, value, ID_LIMIT)
    if (problem) return problem
  }
  return undefined
}

export interface PermissionSendFields extends RequestIds {
  tool: string
  target: string
}

export interface SlotSendFields {
  id: string
  campaign: string
  machine: string
  session: string
}

/** Why the server's id limits refuse this slot ask, if they do. */
export function slotSendProblem(fields: SlotSendFields): string | undefined {
  for (const [label, value] of [
    ["campaign", fields.campaign],
    ["machine", fields.machine],
    ["session", fields.session],
    ["slot id", fields.id],
  ] as const) {
    if (value.trim() === "") return `${label} is required.`
    const problem = tooLong(label, value, ID_LIMIT)
    if (problem) return problem
  }
  return undefined
}

/** Why the server's limits refuse this permission ask, if they do. */
export function permissionSendProblem(fields: PermissionSendFields): string | undefined {
  const ids = requestIdsProblem(fields)
  if (ids) return ids
  if (fields.tool.trim() === "") return "tool is required."
  const tool = tooLong("tool", fields.tool, TEXT_LIMIT)
  if (tool) return tool
  if (fields.target.trim() === "") return "target is required."
  const target = tooLong("target", fields.target, TEXT_LIMIT)
  if (target) return `${target} The server truncates it and cannot approve it.`
  return undefined
}

/** Why the server's limits refuse these already mapped questions, if they do. */
export function questionListProblem(raw: unknown): string | undefined {
  if (!Array.isArray(raw)) return "questions are not a list."
  if (raw.length === 0) return "questions must not be empty."
  if (raw.length > MAX_QUESTIONS)
    return `the form has ${raw.length} questions; the server accepts at most ${MAX_QUESTIONS}.`
  for (const item of raw) {
    const question = asRecord(item)
    if (!question) return "a question is not an object."
    if (question.header !== undefined && typeof question.header !== "string")
      return "a question header must be a string."
    const head = typeof question.header === "string" ? question.header : ""
    if (question.question !== undefined && typeof question.question !== "string")
      return "a question must be a string."
    const text = typeof question.question === "string" ? question.question : ""
    if (text.trim() === "") return "a question is empty; the server requires question text."
    if (question.options !== undefined && !Array.isArray(question.options))
      return "a question's options are not a list."
    const options: unknown[] = Array.isArray(question.options) ? question.options : []
    if (options.length > MAX_OPTIONS)
      return `a question has ${options.length} options; the server accepts at most ${MAX_OPTIONS}.`
    for (const rawOption of options) {
      const option = asRecord(rawOption)
      if (!option) return "a question option is not an object."
      if (typeof option.label !== "string" || option.label.trim() === "") return "a question option has no label."
      if (option.description !== undefined && typeof option.description !== "string")
        return "a question option description must be a string."
      const description = typeof option.description === "string" ? option.description : ""
      const labelLong = tooLong("a question option label", option.label, TEXT_LIMIT)
      if (labelLong) return labelLong
      const descriptionLong = tooLong("a question option description", description, TEXT_LIMIT)
      if (descriptionLong) return descriptionLong
    }
    const headLong = tooLong("a question header", head, TEXT_LIMIT)
    if (headLong) return headLong
    const questionLong = tooLong("a question", text, TEXT_LIMIT)
    if (questionLong) return questionLong
  }
  return undefined
}

const TOKEN_PATTERNS: Array<{ re: RegExp; boundary: boolean }> = [
  { re: /github_pat_[A-Za-z0-9_]{8,}/g, boundary: true },
  { re: /gh[pousr]_[A-Za-z0-9]{8,}/g, boundary: true },
  { re: /sk-[A-Za-z0-9_-]{8,}/g, boundary: true },
  { re: /sk_(?:live|test)_[A-Za-z0-9]{8,}/g, boundary: true },
  { re: /AKIA[0-9A-Z]{16}/g, boundary: true },
  { re: /xox[baprs]-[A-Za-z0-9-]{4,}/g, boundary: true },
  { re: /-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----/g, boundary: false },
  { re: /eyJ[A-Za-z0-9_-]{8,}\.eyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}/g, boundary: false },
]

const hex = (char: string): boolean => /[0-9A-Fa-f]/.test(char)

function boundaryOk(text: string, index: number): boolean {
  if (index === 0) return true
  const prev = text[index - 1]!
  if (!/[A-Za-z0-9]/.test(prev)) return true
  if (index >= 3 && text[index - 3] === "%" && hex(text[index - 2]!) && hex(prev)) return true
  if (index >= 2 && text[index - 2] === "\\" && /[nrt]/.test(prev)) return true
  if (
    index >= 6 &&
    text[index - 6] === "\\" &&
    text[index - 5] === "u" &&
    [index - 4, index - 3, index - 2, index - 1].every((at) => hex(text[at]!))
  )
    return true
  return false
}

const mask = (value: string): string => `${[...value].slice(0, 4).join("")}... (${[...value].length} chars)`

/** Removes the secret-looking text `crates/core/src/secrets.rs` masks; deadbolt refs do not match. */
export function redactSecrets(text: string): string {
  let out = text
  for (const { re, boundary } of TOKEN_PATTERNS) {
    re.lastIndex = 0
    const matches: Array<{ start: number; end: number; text: string }> = []
    for (const match of out.matchAll(re)) {
      const start = match.index ?? 0
      if (boundary && !boundaryOk(out, start)) continue
      matches.push({ start, end: start + match[0].length, text: match[0] })
    }
    if (matches.length === 0) continue
    let rebuilt = ""
    let last = 0
    for (const found of matches) {
      if (found.start < last) continue
      rebuilt += out.slice(last, found.start) + mask(found.text)
      last = found.end
    }
    out = rebuilt + out.slice(last)
  }
  return out
}

/** Redacts every string in a JSON-like value. */
export function redactDeep(value: unknown): unknown {
  if (typeof value === "string") return redactSecrets(value)
  if (Array.isArray(value)) return value.map(redactDeep)
  const record = asRecord(value)
  if (record) return Object.fromEntries(Object.entries(record).map(([key, one]) => [key, redactDeep(one)]))
  return value
}

export interface PermissionLike {
  id: string
  sessionID?: string
  action: string
  resources?: unknown
  metadata?: unknown
  message?: unknown
  source?: unknown
}

const strings = (value: unknown): string[] =>
  Array.isArray(value) ? value.filter((one): one is string => typeof one === "string") : []

export interface PermissionCall {
  command?: string
  input?: unknown
}

/** The page's tool, target and detail for an OpenCode permission ask. */
export function permissionDetails(
  permission: PermissionLike,
  call: PermissionCall = {},
): { tool: string; target: string; detail: string } {
  const resources = strings(permission.resources)
  const metadata = asRecord(permission.metadata)
  const files = Array.isArray(metadata?.files)
    ? metadata.files.flatMap((one) => {
        const file = asRecord(one)
        return file ? [file] : []
      })
    : []
  const message = typeof permission.message === "string" ? permission.message : ""
  const unknown = (): string => `unknown ${permission.action || "command"} for ${permission.id}`
  const rawInput = metadata?.input !== undefined ? metadata.input : call.input
  const args = rawInput !== undefined ? JSON.stringify(rawInput) : undefined
  let target: string
  let detail: string
  switch (permission.action) {
    case "shell":
      target = call.command ?? unknown()
      detail = message
      break
    case "edit": {
      const paths = files.map((file) => file.file).filter((path): path is string => typeof path === "string" && path !== "")
      target = (paths.length > 0 ? paths : resources).join("\n") || unknown()
      detail = files
        .map((file) => file.patch)
        .filter((patch): patch is string => typeof patch === "string" && patch !== "")
        .join("\n")
      if (!detail) detail = message
      break
    }
    case "external_directory":
      target = resources.join("\n") || unknown()
      detail = call.command ?? message
      break
    default:
      if (args !== undefined) {
        // The arguments bind a campaign grant to this exact change and are shown in full.
        target = args
        detail = message.trim() !== "" ? `${args}\n\n${message}` : args
      } else {
        target = unknown()
        detail = message
      }
  }
  // Raw text goes to the server: it hashes the raw target before masking, so
  // masking here would let a grant match a different command.
  return { tool: permission.action || "unknown", target, detail }
}

export interface FormQuestions {
  questions: Array<Record<string, unknown>>
  keys: string[]
  multiple: boolean[]
  /** Why the server would refuse this form, if it would. */
  problem?: string
}

/** Maps OpenCode's question form fields onto the contract's questions list. */
export function formQuestions(form: Record<string, unknown>): FormQuestions {
  const empty = (problem: string): FormQuestions => ({ questions: [], keys: [], multiple: [], problem })
  if (form.fields !== undefined && form.fields !== null && !Array.isArray(form.fields))
    return empty("the form's fields are not a list.")
  const rawFields: unknown[] = Array.isArray(form.fields) ? form.fields : []
  if (rawFields.length > MAX_QUESTIONS)
    return empty(`the form has ${rawFields.length} questions; the server accepts at most ${MAX_QUESTIONS}.`)
  const questions: Array<Record<string, unknown>> = []
  const keys: string[] = []
  const multiple: boolean[] = []
  for (const raw of rawFields) {
    const field = asRecord(raw)
    if (!field) return empty("a question field is not an object.")
    const key = typeof field.key === "string" ? field.key : ""
    if (!key) return empty("a question field has no key to answer with.")
    if (field.title !== undefined && field.title !== null && typeof field.title !== "string")
      return empty("a question field title must be a string.")
    if (field.description !== undefined && field.description !== null && typeof field.description !== "string")
      return empty("a question field description must be a string.")
    const title = typeof field.title === "string" ? field.title : ""
    const description = typeof field.description === "string" ? field.description : ""
    const question = description || title
    if (question.trim() === "") return empty("a question is empty; the server requires question text.")
    const headLong = tooLong("a question header", title, TEXT_LIMIT)
    if (headLong) return empty(headLong)
    const questionLong = tooLong("a question", question, TEXT_LIMIT)
    if (questionLong) return empty(questionLong)
    if (field.options !== undefined && field.options !== null && !Array.isArray(field.options))
      return empty("a question's options are not a list.")
    const rawOptions: unknown[] = Array.isArray(field.options) ? field.options : []
    if (rawOptions.length > MAX_OPTIONS)
      return empty(`a question has ${rawOptions.length} options; the server accepts at most ${MAX_OPTIONS}.`)
    const options: Array<Record<string, unknown>> = []
    for (const rawOption of rawOptions) {
      const option = asRecord(rawOption)
      if (!option) return empty("a question option is not an object.")
      const label =
        typeof option.label === "string" ? option.label : typeof option.value === "string" ? option.value : ""
      if (label.trim() === "") return empty("a question option has no label.")
      const labelLong = tooLong("a question option label", label, TEXT_LIMIT)
      if (labelLong) return empty(labelLong)
      if (option.description !== undefined && option.description !== null && typeof option.description !== "string")
        return empty("a question option description must be a string.")
      const description = typeof option.description === "string" ? option.description : ""
      const descriptionLong = tooLong("a question option description", description, TEXT_LIMIT)
      if (descriptionLong) return empty(descriptionLong)
      options.push({ label, ...(description !== "" ? { description } : {}) })
    }
    keys.push(key)
    multiple.push(field.type === "multiselect")
    questions.push({
      header: title,
      question,
      options,
      multiple: field.type === "multiselect",
      custom: field.custom === true,
    })
  }
  return { questions, keys, multiple }
}

/** The server's answers for one question form, keyed for OpenCode. `undefined` when unusable. */
export function formAnswer(pending: PendingRequest, decision: Decision): Record<string, string | string[]> | undefined {
  const keys = pending.keys ?? []
  if (keys.length === 0) return undefined
  const multiple = pending.multiple ?? []
  const record = asRecord(decision.answers)
  const list = Array.isArray(decision.answers) ? decision.answers : undefined
  const answer: Record<string, string | string[]> = {}
  for (let index = 0; index < keys.length; index++) {
    const key = keys[index]!
    const raw = record ? record[key] : list?.[index]
    if (multiple[index]) {
      const values = Array.isArray(raw) ? raw : typeof raw === "string" ? [raw] : []
      const chosen = values.filter((one): one is string => typeof one === "string" && one.trim() !== "")
      if (chosen.length > 0) answer[key] = chosen
    } else {
      const first = Array.isArray(raw) ? raw.find((one): one is string => typeof one === "string" && one.trim() !== "") : undefined
      const chosen = typeof raw === "string" && raw.trim() !== "" ? raw : first
      if (chosen !== undefined) answer[key] = chosen
    }
  }
  return Object.keys(answer).length > 0 ? answer : undefined
}

/** A non-empty message for every reject or cancel, whatever the decision carried. */
export function decisionMessage(decision: Decision, fallback: string): string {
  const given = typeof decision.message === "string" && decision.message.trim() !== "" ? decision.message : fallback
  return redactSecrets(given)
}
