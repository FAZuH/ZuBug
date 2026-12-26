// What belongs to the process, not to one loaded instance: a hot reload keeps it.
import { execFileSync } from "node:child_process"
import { randomBytes } from "node:crypto"
import { readFileSync } from "node:fs"

const KILL_AFTER_MS = 3_000

export interface Run {
  running: boolean
  /** Runs finished since the process started. */
  ends: number
  /** When it last started or finished, ms. */
  at: number
}

export interface Shell {
  session: string
  pid: number
  /** The process start time, so a reused pid is never signalled. */
  start?: string
}

export interface CampaignRuntime {
  bootID: string
  runs: Map<string, Run>
  /** Running shells by id, with the session that started each. */
  shells: Map<string, Shell>
  /** Recent shell commands by call id, for permission targets. */
  commands: Map<string, string>
  /** Recent tool inputs by call id, for permission details when the ask carries none. */
  inputs: Map<string, unknown>
}

export function campaignRuntime(): CampaignRuntime {
  const realm = globalThis as { [key: symbol]: CampaignRuntime | undefined }
  return (realm[Symbol.for("zubug.campaign.runtime.v1")] ??= {
    bootID: `b-${randomBytes(6).toString("hex")}`,
    runs: new Map(),
    shells: new Map(),
    commands: new Map(),
    inputs: new Map(),
  })
}

const hasProc = (): boolean => {
  try {
    readFileSync("/proc/self/stat")
    return true
  } catch {
    return false
  }
}

/** Reads a process's identity from /proc, or `ps` on systems without it. */
function processStart(pid: number): { known: boolean; value?: string } {
  if (hasProc()) {
    try {
      const stat = readFileSync(`/proc/${pid}/stat`, "utf8")
      const close = stat.lastIndexOf(")")
      if (close < 0) return { known: true }
      const rest = stat.slice(close + 2).trim().split(/\s+/)
      const start = rest[19]
      return start ? { known: true, value: start } : { known: true }
    } catch {
      return { known: true }
    }
  }
  try {
    const out = execFileSync("ps", ["-o", "lstart=", "-p", String(pid)], {
      encoding: "utf8",
      timeout: 1_000,
      stdio: ["ignore", "pipe", "ignore"],
    }).trim()
    return { known: true, ...(out ? { value: out } : {}) }
  } catch {
    return { known: false }
  }
}

/** The start identity to record when a shell is first seen. */
export function shellStart(pid: number): string | undefined {
  return processStart(pid).value
}

/**
 * Whether `-pid` still names the group we signalled. With the leader gone, no
 * new group can reuse its id unless a process with that pid exists again; a
 * different start time means the pid was reused.
 */
function sameGroup(runtime: CampaignRuntime, id: string, shell: Shell): boolean {
  const current = processStart(shell.pid)
  if (!current.known) return runtime.shells.get(id) === shell
  if (current.value === undefined) return true
  return shell.start !== undefined && shell.start === current.value
}

const signal = (pid: number, name: "SIGTERM" | "SIGKILL"): void => {
  try {
    // The shell leads its own process group.
    process.kill(-pid, name)
  } catch {
    // Already gone.
  }
}

/** Ends the process groups of a session's background shells, which an interrupt leaves running. */
export function killShells(runtime: CampaignRuntime, session: string): void {
  for (const [id, shell] of runtime.shells) {
    if (shell.session !== session) continue
    signal(shell.pid, "SIGTERM")
    setTimeout(() => {
      // The leader may have exited on SIGTERM while a child in its group ignored
      // it, and shell.exited may already have dropped the map entry. Kill the
      // group only while it is still the one signalled (not a reused pid).
      if (!sameGroup(runtime, id, shell)) return
      signal(shell.pid, "SIGKILL")
      if (runtime.shells.get(id) === shell) runtime.shells.delete(id)
    }, KILL_AFTER_MS).unref?.()
  }
}

export const hasShells = (runtime: CampaignRuntime, session: string): boolean =>
  [...runtime.shells.values()].some((shell) => shell.session === session)
