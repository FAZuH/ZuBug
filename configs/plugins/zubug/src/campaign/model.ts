// The machine's model: what the plugin reports, and how it applies the web's
// chosen model to sessions in the workspace.
import { Buffer } from "node:buffer"
import { asRecord } from "../json.js"
import { parseModelRef, type ModelError, type ModelRef, type Stop } from "./protocol.js"
import { fitsId, ID_LIMIT, MAX_LIST_ITEMS, redactSecrets, TEXT_LIMIT } from "./requests.js"
import type { CampaignState } from "./state.js"

export interface ModelSource {
  list?(input?: { location?: { directory?: string } }): Promise<unknown>
  default?(input?: { location?: { directory?: string } }): Promise<unknown>
}

export interface SessionModelActions {
  list?(input?: { directory?: string; cursor?: string; limit?: number }): Promise<unknown>
  switchModel?(input: { sessionID: string; model: ModelRef }): Promise<unknown>
}

export interface ModelDeps {
  state: CampaignState
  session: SessionModelActions
  model?: ModelSource
  directory: string
  now: () => number
  persist: () => Promise<void>
  log: (error: unknown) => void
  bootID: string
}

export interface ModelActions {
  report(): Promise<{ models: ModelRef[]; currentModel: ModelRef | null; modelError: ModelError | null }>
  chosen(): ModelRef | undefined
  recordApplied(sessionID: string, model: ModelRef): void
  accept(model: ModelRef | null | undefined): Promise<void>
  applyToSession(sessionID: string): Promise<void>
  applyToSessionQuietly(sessionID: string): Promise<void>
  observeFailure(error: unknown): Promise<void>
  acknowledgeStop(stop: Stop | null): Promise<void>
  forget(sessionID: string): void
  refusal(): string | undefined
}

export const modelKey = (model: ModelRef): string =>
  `${model.providerID}/${model.id}${model.variant ? `#${model.variant}` : ""}`

export const sameModel = (a: ModelRef, b: ModelRef): boolean =>
  a.providerID === b.providerID && a.id === b.id && (a.variant ?? "") === (b.variant ?? "")

const truncate = (text: string, limit: number): string => {
  if (Buffer.byteLength(text, "utf8") <= limit) return text
  let used = 0
  let cut = ""
  for (const char of text) {
    const size = Buffer.byteLength(char, "utf8")
    if (used + size > limit) break
    used += size
    cut += char
  }
  return cut
}

export async function listModels(source: ModelSource | undefined, directory: string): Promise<ModelRef[]> {
  if (!source?.list) return []
  let raw: unknown
  try {
    raw = await source.list({ location: { directory } })
  } catch {
    return []
  }
  const data = asRecord(raw)?.data ?? raw
  if (!Array.isArray(data)) return []
  const seen = new Set<string>()
  const models: ModelRef[] = []
  for (const item of data) {
    const record = asRecord(item)
    if (!record) continue
    if (record.enabled === false) continue
    if (record.type !== undefined && record.type !== "chat") continue
    const providerID = typeof record.providerID === "string" ? record.providerID : ""
    const id = typeof record.id === "string" ? record.id : ""
    if (!providerID || !id) continue
    if (!fitsId(providerID) || !fitsId(id)) continue
    const key = `${providerID}/${id}`
    if (seen.has(key)) continue
    seen.add(key)
    models.push({ providerID, id })
    if (models.length >= MAX_LIST_ITEMS) break
  }
  return models
}

export async function defaultModel(source: ModelSource | undefined, directory: string): Promise<ModelRef | null> {
  if (!source?.default) return null
  try {
    const raw = await source.default({ location: { directory } })
    const data = asRecord(raw)?.data ?? raw
    return parseModelRef(data) ?? null
  } catch {
    return null
  }
}

const errorText = (error: Record<string, unknown>): string => {
  const response = asRecord(error.response)
  const body = typeof response?.body === "string" ? response.body : ""
  const message = typeof error.message === "string" ? error.message : ""
  return `${body}\n${message}`
}

const detailOf = (error: Record<string, unknown>): string => {
  const raw = errorText(error).trim() || JSON.stringify(error)
  return truncate(redactSecrets(raw), TEXT_LIMIT)
}

export function classifyFailure(raw: unknown): { reason: "model" | "quota"; detail: string } | undefined {
  const error = asRecord(raw)
  if (!error) return undefined
  const type = typeof error.type === "string" ? error.type : ""
  const status = typeof error.status === "number" ? error.status : undefined
  const text = errorText(error).toLowerCase()
  if (type === "provider.quota" || (status === 429 && text.includes("insufficient_quota"))) {
    return { reason: "quota", detail: detailOf(error) }
  }
  if (
    type === "provider.invalid-request" &&
    (status === 404 || text.includes("model_unavailable") || text.includes("model_not_found"))
  ) {
    return { reason: "model", detail: detailOf(error) }
  }
  return undefined
}

async function listWorkspaceSessions(session: SessionModelActions, directory: string): Promise<string[]> {
  if (!session.list) return []
  const seen = new Set<string>()
  const ids: string[] = []
  let cursor: string | undefined
  for (let page = 0; page < 100; page++) {
    let raw: unknown
    try {
      raw = await session.list({ directory, ...(cursor ? { cursor } : {}) })
    } catch {
      break
    }
    const record = asRecord(raw)
    const data = record?.data ?? raw
    if (!Array.isArray(data)) break
    for (const item of data) {
      const entry = asRecord(item)
      const id = typeof entry?.id === "string" ? entry.id : ""
      if (!id || seen.has(id)) continue
      seen.add(id)
      ids.push(id)
    }
    const next = asRecord(record?.cursor)?.next
    if (typeof next !== "string" || !next) break
    cursor = next
  }
  return ids
}

export function createModelActions(deps: ModelDeps): ModelActions {
  const { state } = deps
  let errorSeq = 0

  const supported = (): boolean => state.chosenModel !== undefined

  const chosen = (): ModelRef | undefined => {
    const value = state.chosenModel
    return value && typeof value === "object" ? value : undefined
  }

  const nextErrorId = (): string => {
    const id = `${deps.bootID}-${deps.now()}-${++errorSeq}`
    return fitsId(id) ? id : id.slice(0, ID_LIMIT)
  }

  const recordError = async (reason: "model" | "quota", detail: string): Promise<void> => {
    if (state.modelError) return
    state.modelError = {
      id: nextErrorId(),
      reason,
      detail: truncate(redactSecrets(detail), TEXT_LIMIT),
    }
    await deps.persist()
  }

  const applyToSession = async (sessionID: string): Promise<void> => {
    if (!supported()) return
    const model = chosen()
    if (!model) return
    if (state.modelError) return
    const key = modelKey(model)
    if (state.modelApplied[sessionID] === key) return
    if (!deps.session.switchModel) {
      await recordError("model", "this OpenCode cannot switch a session's model")
      throw new Error("ZuBug campaign: this OpenCode cannot switch a session's model.")
    }
    try {
      await deps.session.switchModel({ sessionID, model })
    } catch (error) {
      const detail = error instanceof Error ? error.message : String(error)
      await recordError("model", `switching ${sessionID} to ${key} failed: ${detail}`)
      throw new Error(`ZuBug campaign: switching the model failed: ${detail}`)
    }
    state.modelApplied[sessionID] = key
    state.currentModel = model
    await deps.persist()
  }

  const applyToSessionQuietly = async (sessionID: string): Promise<void> => {
    try {
      await applyToSession(sessionID)
    } catch (error) {
      if (!state.modelError) deps.log(error)
    }
  }

  const applyToWorkspace = async (): Promise<void> => {
    const model = chosen()
    if (!model) return
    const listed = await listWorkspaceSessions(deps.session, deps.directory)
    const ids = listed.length > 0 ? listed : Object.keys(state.sessions)
    if (ids.length === 0) {
      state.currentModel = model
      await deps.persist()
      return
    }
    for (const id of ids) {
      try {
        await applyToSession(id)
      } catch {
        // The failure is recorded; stop trying while it is pending.
        break
      }
    }
  }

  const sameChosen = (a: ModelRef | null | undefined, b: ModelRef | null | undefined): boolean => {
    if (a === undefined || b === undefined) return a === b
    if (a === null || b === null) return a === b
    return sameModel(a, b)
  }

  const accept = async (model: ModelRef | null | undefined): Promise<void> => {
    if (model === undefined) return
    const previous = state.chosenModel
    const changed = !sameChosen(previous, model)
    state.chosenModel = model
    if (!changed) return
    delete state.modelError
    state.modelApplied = {}
    if (model === null) {
      await deps.persist()
      return
    }
    await deps.persist()
    await applyToWorkspace()
  }

  const currentModelForReport = async (): Promise<ModelRef | null> => {
    if (state.modelError) {
      if (state.currentModel) return state.currentModel
      return defaultModel(deps.model, deps.directory)
    }
    const model = chosen()
    if (model) return model
    if (state.currentModel) return state.currentModel
    return defaultModel(deps.model, deps.directory)
  }

  const report = async (): Promise<{
    models: ModelRef[]
    currentModel: ModelRef | null
    modelError: ModelError | null
  }> => {
    const [models, currentModel] = await Promise.all([
      listModels(deps.model, deps.directory),
      currentModelForReport(),
    ])
    return { models, currentModel, modelError: state.modelError ?? null }
  }

  const observeFailure = async (error: unknown): Promise<void> => {
    if (!supported()) return
    const failure = classifyFailure(error)
    if (!failure) return
    await recordError(failure.reason, failure.detail)
  }

  const acknowledgeStop = async (stop: Stop | null): Promise<void> => {
    if (!stop || stop.scope !== "machine") return
    if (stop.cause !== "model" && stop.cause !== "quota") return
    if (!state.modelError) return
    delete state.modelError
    await deps.persist()
  }

  const forget = (sessionID: string): void => {
    if (state.modelApplied[sessionID] === undefined) return
    delete state.modelApplied[sessionID]
    void deps.persist()
  }

  const recordApplied = (sessionID: string, model: ModelRef): void => {
    state.modelApplied[sessionID] = modelKey(model)
    state.currentModel = model
  }

  const refusal = (): string | undefined => {
    const error = state.modelError
    if (!error) return undefined
    return error.reason === "quota"
      ? `the provider quota is exhausted (${error.detail})`
      : `the machine's model is unavailable (${error.detail})`
  }

  return {
    report,
    chosen,
    recordApplied,
    accept,
    applyToSession,
    applyToSessionQuietly,
    observeFailure,
    acknowledgeStop,
    forget,
    refusal,
  }
}
