// The wire shapes of requests and the rules for what goes on the page.
import { asRecord } from "../json.js"
import type { Decision } from "./protocol.js"
import type { PendingRequest } from "./state.js"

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

/** The page's tool, target and detail for an OpenCode permission ask. */
export function permissionDetails(permission: PermissionLike, command?: string): { tool: string; target: string; detail: string } {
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
  let target: string
  let detail: string
  switch (permission.action) {
    case "shell":
      target = command ?? unknown()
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
      detail = command ?? message
      break
    default:
      target = unknown()
      detail = message
  }
  // Raw text goes to the server: it hashes the raw target before masking, so
  // masking here would let a grant match a different command.
  return { tool: permission.action || "unknown", target, detail }
}

export interface FormQuestions {
  questions: Array<Record<string, unknown>>
  keys: string[]
  multiple: boolean[]
}

/** Maps OpenCode's question form fields onto the contract's questions list. */
export function formQuestions(form: Record<string, unknown>): FormQuestions {
  const fields = Array.isArray(form.fields)
    ? form.fields.flatMap((one) => {
        const field = asRecord(one)
        return field ? [field] : []
      })
    : []
  const questions: Array<Record<string, unknown>> = []
  const keys: string[] = []
  const multiple: boolean[] = []
  for (const field of fields) {
    const key = typeof field.key === "string" ? field.key : undefined
    if (!key) continue
    keys.push(key)
    const multi = field.type === "multiselect"
    multiple.push(multi)
    const options = Array.isArray(field.options)
      ? field.options.flatMap((one) => {
          const option = asRecord(one)
          if (!option) return []
          const label = typeof option.label === "string" ? option.label : typeof option.value === "string" ? option.value : ""
          if (!label) return []
          const description = typeof option.description === "string" && option.description !== "" ? option.description : undefined
          return [{ label, ...(description ? { description } : {}) }]
        })
      : []
    const title = typeof field.title === "string" ? field.title : ""
    const description = typeof field.description === "string" ? field.description : ""
    questions.push({
      header: title,
      question: description || title,
      options,
      multiple: multi,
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
