// The labels the web app, the plugin and the skills rely on. Set after the board
// action, which counts even when a label write fails.
import { BoardError, errorMessage, type BoardClient } from "../../lib/board.js"

const TRIES = 3
export const LABEL_MAX = 256

export interface Change {
  set?: Record<string, string>
  unset?: string[]
  /** Only if the labels still have these values. */
  if?: Record<string, string>
}

/** `undefined`, or the warning the answer carries. */
export async function writeLabels(client: BoardClient, as: string, id: string, change: Change): Promise<string | undefined> {
  let failed = ""
  for (let tries = 0; tries < TRIES; tries++) {
    try {
      await client.post(as, `/messages/${id}/labels`, change as Record<string, unknown>)
      return
    } catch (error) {
      // Somebody else's name is there now, which is what `if` protects.
      if (error instanceof BoardError && error.code === "label_conflict") return
      failed = errorMessage(error)
    }
  }
  return `Warning: the labels of #${id} were not updated (${failed}); the action itself counts.`
}

export const claimedChange = (name: string, machine: string, now: number): Change => ({
  set: { "claimed-by": name, "claimed-at": new Date(now).toISOString(), machine },
  unset: ["blocked-by", "blocked-at", "block-until", "block-ended", "progress", "ended-by", "ended-at", "ended-day"],
})

/** Takes a claim's name off, only while it is still `holder`'s. */
export const unclaimedChange = (holder: string): Change => ({
  unset: ["claimed-by"],
  if: { "claimed-by": holder },
})

/** As above for a release, which also drops the progress note: nobody is on it now. */
export const releasedChange = (holder: string): Change => ({
  ...unclaimedChange(holder),
  unset: ["claimed-by", "progress", "block-ended"],
})

export const endedChange = (name: string, now: number): Change => {
  const at = new Date(now).toISOString()
  return { set: { "ended-by": name, "ended-at": at, "ended-day": at.slice(0, 10) } }
}

export const progressLabel = (note: string): string => note.replace(/\s+/g, " ").trim().slice(0, LABEL_MAX)
