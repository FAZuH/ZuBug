// Pure rules: which stop applies, with the server there or not, and when to check in.
import type { Stop, Tokens } from "./protocol.js"
import type { CampaignState } from "./state.js"

export const CHECK_IN_MS = 5_000
export const CHECK_IN_MAX_MS = 60_000
/** A slot expires 90 s after its last renewal. */
export const CHECK_IN_HELD_MAX_MS = 30_000

export const nextDelay = (previous: number, ok: boolean, holdsSlots: boolean, base = CHECK_IN_MS): number =>
  ok ? base : Math.min(previous * 2, holdsSlots ? CHECK_IN_HELD_MAX_MS : CHECK_IN_MAX_MS)

/** What a token budget sums: everything but cache reads. */
export const budgetTokens = (tokens: Tokens): number =>
  tokens.input + tokens.output + tokens.reasoning + tokens.cache_write

export const countedTokens = (state: CampaignState): number =>
  Object.values(state.sessions).reduce(
    (sum, session) =>
      session.counts && session.campaign === state.campaign?.id ? sum + budgetTokens(session.tokens) : sum,
    0,
  )

const strictness = (stop: Stop): number => (stop.interrupt ? 3 : stop.mode === "soft" ? 1 : 2)

/**
 * Without the server: the last limits, with time and tokens carried on from
 * what it last said.
 */
function localStop(state: CampaignState, now: number): Stop | undefined {
  if (state.syncedAt === undefined) return undefined
  const elapsed = Math.max(0, now - state.syncedAt) / 1000
  const spent = Math.max(0, countedTokens(state) - state.syncedTokens)
  const reached = state.limits.flatMap((limit) => {
    if (limit.budget !== "time_seconds" && limit.budget !== "tokens") return []
    const used = limit.used + (limit.budget === "tokens" ? spent : elapsed)
    return used >= limit.limit ? [{ limit, used }] : []
  })
  if (reached.length === 0) return undefined
  state.localSince ??= now
  const waited = (now - state.localSince) / 1000
  return reached
    .map(({ limit, used }): Stop => {
      const mode = limit.mode ?? "warn"
      const interrupt =
        mode === "force" ||
        (mode === "warn" && (used * 100 >= limit.limit * state.warnGrace.percent || waited >= state.warnGrace.seconds))
      return { scope: limit.scope === "machine" ? "machine" : "fleet", cause: "budget", budget: limit.budget, mode, interrupt }
    })
    .sort((a, b) => strictness(b) - strictness(a))[0]
}

/** The stop in force now. Notes in `state` when a local estimate first reached a limit. */
export function effectiveStop(state: CampaignState, online: boolean, now: number): Stop | null {
  const server = state.stop
  if (online) return server
  // The server cannot say `interrupt` any more, so the grace time counts here.
  const escalated =
    server?.mode === "warn" && !server.interrupt && state.stopSeenAt !== undefined
      ? { ...server, interrupt: now - state.stopSeenAt >= state.warnGrace.seconds * 1000 }
      : server
  const local = localStop(state, now)
  if (!local) return escalated
  return escalated && strictness(escalated) >= strictness(local) ? escalated : local
}
