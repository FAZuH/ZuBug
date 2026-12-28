// The campaign root sessions: created once per campaign and told what the
// campaign asks for. Restored state stops a restart from creating them again.
import { asRecord } from "../json.js"
import type { Campaign, ModelRef } from "./protocol.js"
import type { Registry } from "./registry.js"
import type { CampaignState, RootRole } from "./state.js"

export interface SessionCreator {
  create?(input: { title: string; agent?: string; model?: ModelRef }): Promise<unknown>
  prompt?(input: { sessionID: string; text: string }): Promise<unknown>
  get?(input: { sessionID: string }): Promise<unknown>
}

export interface SessionModelSource {
  chosen(): ModelRef | undefined
  recordApplied(sessionID: string, model: ModelRef): void
}

export interface SessionStarterDeps {
  state: CampaignState
  registry: Registry
  session: SessionCreator
  model?: SessionModelSource
  /** Whether the workspace's OpenCode exposes this agent id. */
  hasAgent?: (agent: string) => Promise<boolean>
  persist: () => Promise<void>
  log: (error: unknown) => void
}

const ROLES: RootRole[] = ["coordinator", "orchestrator"]
const ROLE_AGENT: Record<RootRole, string> = { coordinator: "coordinator", orchestrator: "foreman" }
const ROLE_NAME: Record<RootRole, string> = { coordinator: "coordinator", orchestrator: "foreman" }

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
      ? "Turn this campaign into hunts and board tasks. First list the campaign's existing tasks with zboard_tasks; do not create duplicates. For each requested program, run scout to check it and update its record, then create tasks. Every task carries the task label; you do not hunt or look for new programs on your own."
      : "You are the campaign foreman. Run this campaign's board tasks. Take only tasks with the task label; do not hunt outside them.",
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
    /** Creates and briefs the roles the assignment asks for, once per campaign.
     *  Before any replacement is created or prompted, `withdraw` closes pending
     *  requests of campaign sessions that are no longer rooted. */
    async ensure(campaign: Campaign, withdraw: () => Promise<void>): Promise<void> {
      if (campaign.status !== "running") return
      const assignment = campaign.assignment
      const wanted = ROLES.filter((role) =>
        role === "coordinator" ? assignment?.coordinator === true : assignment?.orchestrator === true,
      )
      for (const role of wanted) {
        const root = deps.state.roots[campaign.id]?.[role]
        if (!root) continue
        // A persisted root whose session vanished (deleted, restored away, or
        // a stale record from before deletion cleared roots) is not current.
        let missing = !deps.state.sessions[root.id]
        if (!missing && deps.session.get) {
          try {
            const answer = await deps.session.get({ sessionID: root.id })
            const info = asRecord(asRecord(answer)?.data ?? answer)
            if (!info) missing = true
          } catch (error) {
            const message = error instanceof Error ? error.message : String(error)
            if (/not found|no such session|unknown session/i.test(message)) missing = true
          }
        }
        if (!missing) continue
        delete deps.state.sessions[root.id]
        const roots = deps.state.roots[campaign.id]
        if (roots) {
          delete roots[role]
          if (Object.keys(roots).length === 0) delete deps.state.roots[campaign.id]
        }
        await deps.persist()
      }
      try {
        await withdraw()
      } catch (error) {
        deps.log(new Error(`campaign root requests: ${error instanceof Error ? error.message : String(error)}`))
      }
      for (const role of wanted) {
        const name = ROLE_NAME[role]
        const agent = ROLE_AGENT[role]
        const key = `${campaign.id}:${role}`
        let root = deps.state.roots[campaign.id]?.[role]
        if (!root) {
          if (!deps.session.create) {
            fail(`${key}:create`, `campaign ${name} session not created`, new Error("the host has no session.create"))
            continue
          }
          if (deps.hasAgent && !(await deps.hasAgent(agent).catch(() => false))) {
            // Never fall back to another agent: old installs lack the agent file.
            fail(`${key}:agent`, `campaign ${name} session not created`, new Error(`the ${agent} agent is not available in this workspace`))
            continue
          }
          const model = deps.model?.chosen()
          let created: unknown
          try {
            created = await deps.session.create({
              title: `ZuBug campaign ${campaign.id} ${name}`,
              agent,
              ...(model ? { model } : {}),
            })
          } catch (error) {
            fail(`${key}:create`, `campaign ${name} session not created`, error)
            continue
          }
          const id = asRecord(created)?.id
          if (typeof id !== "string" || !id) {
            fail(`${key}:create`, `campaign ${name} session not created`, new Error("session.create answered without an id"))
            continue
          }
          root = { id, briefed: false }
          const roots = (deps.state.roots[campaign.id] ??= {})
          roots[role] = root
          deps.state.roots[campaign.id] = roots
          deps.registry.register(id, role, campaign.id)
          if (model) deps.model?.recordApplied(id, model)
          await deps.persist()
        }
        if (root.briefed) continue
        if (!deps.session.prompt) {
          fail(`${key}:prompt`, `campaign ${name} session not briefed`, new Error("the host has no session.prompt"))
          continue
        }
        try {
          await deps.session.prompt({ sessionID: root.id, text: campaignBrief(campaign, role) })
          root.briefed = true
          await deps.persist()
        } catch (error) {
          fail(`${key}:prompt`, `campaign ${name} session not briefed`, error)
        }
      }
    },
  }
}
