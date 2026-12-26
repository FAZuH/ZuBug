// The campaign root sessions: created once per campaign and told what the
// campaign asks for. Restored state stops a restart from creating them again.
import { asRecord } from "../json.js"
import type { Campaign } from "./protocol.js"
import type { Registry } from "./registry.js"
import type { CampaignState, RootRole } from "./state.js"

export interface SessionCreator {
  create?(input: { title: string; agent?: string }): Promise<unknown>
  prompt?(input: { sessionID: string; text: string }): Promise<unknown>
}

export interface SessionStarterDeps {
  state: CampaignState
  registry: Registry
  session: SessionCreator
  persist: () => Promise<void>
  log: (error: unknown) => void
}

const ROLES: RootRole[] = ["coordinator", "orchestrator"]

/** The opening instruction of a campaign root session. */
export function campaignBrief(campaign: Campaign, role: RootRole): string {
  const lines = [
    `ZuBug campaign ${campaign.id}.`,
    `Programs: ${campaign.programs.length > 0 ? campaign.programs.join(", ") : "none"}`,
    `Targets: ${campaign.targets.length > 0 ? campaign.targets.join(", ") : "none"}`,
    `Instruction: ${campaign.instruction ?? ""}`,
  ]
  if (campaign.task_label) lines.push(`Task label: ${campaign.task_label}`)
  lines.push(
    "",
    role === "coordinator"
      ? "Turn this campaign into hunts and board tasks. Every task carries the task label; you do not hunt."
      : "Run this campaign's board tasks. Take only tasks with the task label; do not hunt outside them.",
  )
  return lines.join("\n")
}

export function createSessionStarter(deps: SessionStarterDeps) {
  const logged = new Set<string>()
  const fail = (key: string, what: string, error: unknown): void => {
    if (logged.has(key)) return
    logged.add(key)
    deps.log(new Error(`${what}: ${error instanceof Error ? error.message : String(error)}`))
  }

  return {
    /** Creates and briefs the roles the assignment asks for, once per campaign. */
    async ensure(campaign: Campaign): Promise<void> {
      if (campaign.status !== "running") return
      const assignment = campaign.assignment
      for (const role of ROLES) {
        const wanted = role === "coordinator" ? assignment?.coordinator === true : assignment?.orchestrator === true
        if (!wanted) continue
        const key = `${campaign.id}:${role}`
        let root = deps.state.roots[campaign.id]?.[role]
        if (!root) {
          if (!deps.session.create) {
            fail(`${key}:create`, `campaign ${role} session not created`, new Error("the host has no session.create"))
            continue
          }
          let created: unknown
          try {
            created = await deps.session.create({
              title: `ZuBug campaign ${campaign.id} ${role}`,
              ...(role === "coordinator" ? { agent: "coordinator" } : {}),
            })
          } catch (error) {
            fail(`${key}:create`, `campaign ${role} session not created`, error)
            continue
          }
          const id = asRecord(created)?.id
          if (typeof id !== "string" || !id) {
            fail(`${key}:create`, `campaign ${role} session not created`, new Error("session.create answered without an id"))
            continue
          }
          root = { id, briefed: false }
          const roots = (deps.state.roots[campaign.id] ??= {})
          roots[role] = root
          deps.state.roots[campaign.id] = roots
          deps.registry.register(id, role, campaign.id)
          await deps.persist()
        }
        if (root.briefed) continue
        if (!deps.session.prompt) {
          fail(`${key}:prompt`, `campaign ${role} session not briefed`, new Error("the host has no session.prompt"))
          continue
        }
        try {
          await deps.session.prompt({ sessionID: root.id, text: campaignBrief(campaign, role) })
          root.briefed = true
          await deps.persist()
        } catch (error) {
          fail(`${key}:prompt`, `campaign ${role} session not briefed`, error)
        }
      }
    },
  }
}
