// What belongs to the process, not to one loaded instance: a hot reload keeps it.
import { randomBytes } from "node:crypto"

const KILL_AFTER_MS = 3_000

export interface Run {
  running: boolean
  /** Runs finished since the process started. */
  ends: number
  /** When it last started or finished, ms. */
  at: number
}

export interface CampaignRuntime {
  bootID: string
  runs: Map<string, Run>
  /** Running shells by id, with the session that started each. */
  shells: Map<string, { session: string; pid: number }>
}

export function campaignRuntime(): CampaignRuntime {
  const realm = globalThis as { [key: symbol]: CampaignRuntime | undefined }
  return (realm[Symbol.for("zubug.campaign.runtime.v1")] ??= {
    bootID: `b-${randomBytes(6).toString("hex")}`,
    runs: new Map(),
    shells: new Map(),
  })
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
      // Only the shell still tracked under this id: an exited or replaced shell
      // must not be signalled again by a reused process id.
      if (runtime.shells.get(id) !== shell) return
      signal(shell.pid, "SIGKILL")
      runtime.shells.delete(id)
    }, KILL_AFTER_MS).unref?.()
  }
}

export const hasShells = (runtime: CampaignRuntime, session: string): boolean =>
  [...runtime.shells.values()].some((shell) => shell.session === session)
