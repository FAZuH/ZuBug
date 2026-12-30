// Which sessions belong to a campaign: the roots the plugin creates, and their
// descendants. Every other session is left alone and never reported.
import { asRecord } from "../json.js"
import { NO_TOKENS, raiseTokens } from "./protocol.js"
import type { CampaignSession, CampaignState, RootRole } from "./state.js"

/** Reviewing is not hunting, so the review desk is not counted. */
const NOT_COUNTED = new Set(["review-desk", "review-assistant"])

export const countsAsChild = (parent: CampaignSession, agent: string | undefined): boolean =>
  (parent.role === "orchestrator" || parent.counts || (parent.role === "coordinator" && agent === "scout")) &&
  !(agent && NOT_COUNTED.has(agent))

export interface SessionSource {
  get(input: { sessionID: string }): Promise<unknown>
  list?(input: { parentID: string }): Promise<unknown>
}

const unwrap = (answer: unknown): Record<string, unknown> | undefined =>
  asRecord(asRecord(answer)?.data ?? answer)

export function createRegistry(state: () => CampaignState, source: SessionSource, added: () => void = () => {}) {
  const outsiders = new Set<string>()

  const child = (
    sessionID: string,
    parentID: string,
    agent: string | undefined,
    tokens?: unknown,
  ): CampaignSession | undefined => {
    const known = state().sessions[sessionID]
    if (known) return known
    const parent = state().sessions[parentID]
    if (!parent) return undefined
    outsiders.delete(sessionID)
    const entry: CampaignSession = {
      role: "member",
      parent: parentID,
      ...(agent ? { agent } : {}),
      campaign: parent.campaign,
      counts: countsAsChild(parent, agent),
      tokens: raiseTokens(NO_TOKENS, tokens),
    }
    state().sessions[sessionID] = entry
    added()
    return entry
  }

  const resolve = async (sessionID: string): Promise<CampaignSession | undefined> => {
    const known = state().sessions[sessionID]
    if (known) return known
    // With no campaign session at all there is nothing to descend from.
    if (outsiders.has(sessionID) || Object.keys(state().sessions).length === 0) return undefined
    let info: Record<string, unknown> | undefined
    try {
      info = unwrap(await source.get({ sessionID }))
    } catch {
      // Not remembered: the next call asks again.
      return undefined
    }
    const parentID = typeof info?.parentID === "string" ? info.parentID : ""
    if (!parentID || !(await resolve(parentID))) {
      outsiders.add(sessionID)
      return undefined
    }
    return child(sessionID, parentID, typeof info!.agent === "string" ? info!.agent : undefined, info!.tokens)
  }

  return {
    child,
    resolve,
    register(sessionID: string, role: RootRole, campaign: string): CampaignSession {
      // Anything looked up before may hang under this one.
      outsiders.clear()
      const existing = state().sessions[sessionID]
      if (existing) {
        if (existing.campaign !== campaign) {
          existing.campaign = campaign
          existing.over = false
          existing.latched = false
        }
        return existing
      }
      return (state().sessions[sessionID] = { role, campaign, counts: false, tokens: { ...NO_TOKENS } })
    },
    /** Finds descendants no hook or event has shown yet. */
    async discover(parents: string[]): Promise<void> {
      const queue = [...parents]
      for (let next = queue.shift(); next !== undefined; next = queue.shift()) {
        let found: unknown
        try {
          found = asRecord(await source.list?.({ parentID: next }))?.data
        } catch {
          continue
        }
        if (!Array.isArray(found)) continue
        for (const one of found) {
          const info = asRecord(one)
          if (typeof info?.id !== "string") continue
          child(info.id, next, typeof info.agent === "string" ? info.agent : undefined, info.tokens)
          queue.push(info.id)
        }
      }
    },
    async refresh(sessionID: string): Promise<void> {
      const entry = state().sessions[sessionID]
      if (!entry) return
      try {
        entry.tokens = raiseTokens(entry.tokens, unwrap(await source.get({ sessionID }))?.tokens)
      } catch {
        // The last numbers stay.
      }
    },
  }
}

export type Registry = ReturnType<typeof createRegistry>
