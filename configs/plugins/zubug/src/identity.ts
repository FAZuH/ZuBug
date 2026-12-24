import { execFileSync } from "node:child_process"
import { createHash } from "node:crypto"
import { hostname } from "node:os"
import { basename, dirname, isAbsolute, resolve } from "node:path"

export const AGENT_ENV = "ZB_AGENT_ID"
const SESSION_PREFIX = "opencode-"

// Session-derived agent name: stable for the life of the session (the session
// id survives restarts), short, and built only from a hash so it never carries
// a path, user name or machine name.
export function sessionAgentName(sessionID: string): string {
  return `${SESSION_PREFIX}${createHash("sha256").update(sessionID).digest("hex").slice(0, 8)}`
}

// ZB_AGENT_ID is the same agent id the zb CLI uses; a blank value falls back
// to the session-derived name. With a board, `boardName` makes the name.
export function resolveAgentName(env: Record<string, string | undefined>, sessionID: string): string {
  const configured = env[AGENT_ENV]?.trim()
  return configured ? configured : sessionAgentName(sessionID)
}

// The machine named in a presence report: HOSTNAME when set (the zb CLI reads
// the same), otherwise the kernel host name.
export function machineName(env: Record<string, string | undefined> = process.env): string {
  const configured = env.HOSTNAME?.trim()
  return configured ? configured : hostname()
}

// The project key is the session directory, canonicalized through git's common
// dir so every worktree of one repository shares a key. Non-git directories
// (or a directory git cannot resolve) are used as given.
export function canonicalProject(dir: string): string {
  try {
    const common = execFileSync("git", ["-C", dir, "rev-parse", "--git-common-dir"], {
      encoding: "utf8",
      timeout: 2000,
      stdio: ["ignore", "pipe", "ignore"],
    }).trim()
    if (!common) return dir
    const gitDir = isAbsolute(common) ? common : resolve(dir, common)
    return basename(gitDir) === ".git" ? dirname(gitDir) : gitDir
  } catch {
    return dir
  }
}
