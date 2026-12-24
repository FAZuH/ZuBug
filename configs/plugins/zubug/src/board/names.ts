// What a session is called on the board, in presence, events and pause.
import { createHash } from "node:crypto"
import { AGENT_ENV } from "../identity.js"

const MAX_NAME = 40
const HASH_CHARS = 8

export const PRINCIPAL = "zubug:user:hunt"

/** The board learns a name at its first post, so the id is built, not looked up. */
export const actorOf = (name: string): string => `${PRINCIPAL}+${name}`

export function boardName(env: Record<string, string | undefined>, agent: string | undefined, sessionID: string): string {
  const role = (env[AGENT_ENV]?.trim() || agent || "")
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^[^a-z]+/, "")
    .slice(0, MAX_NAME - HASH_CHARS - 1)
    .replace(/-+$/, "")
  return `${role || "agent"}-${createHash("sha256").update(sessionID).digest("hex").slice(0, HASH_CHARS)}`
}
