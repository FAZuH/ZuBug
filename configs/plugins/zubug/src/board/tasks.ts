// Reading the hunt channels.
import { nameOf, type BoardClient, type Message } from "../../lib/board.js"
import { PRINCIPAL } from "./names.js"
import { CHANNELS, COORDINATOR, REVIEW_ASK, REVIEW_ASSISTANT } from "./settings.js"

const PAGE = 500
const RANK: Record<string, number> = { high: 0, normal: 1, low: 2 }

export async function listTasks(
  client: BoardClient,
  as: string,
  state: string | undefined,
  labels: Record<string, string | undefined> = {},
): Promise<Message[]> {
  const label = Object.entries(labels).flatMap(([key, value]) => (value === undefined ? [] : [`${key}=${value}`]))
  const all: Message[] = []
  let after: string | undefined
  for (;;) {
    const page = await client.get<{ tasks: Array<{ message: Message }>; cursor?: string | null }>(as, "/tasks", {
      channel: CHANNELS,
      state,
      label,
      limit: PAGE,
      after,
    })
    all.push(...page.tasks.map((task) => task.message))
    if (page.tasks.length < PAGE || !page.cursor || page.cursor === after) return all
    after = page.cursor
  }
}

export const readTask = async (client: BoardClient, as: string, id: string): Promise<Message> =>
  (await client.get<{ message: Message }>(as, `/messages/${id}`, { limit: 1 })).message

export const isReviewAssistant = (session: { agent?: string }): boolean => session.agent === REVIEW_ASSISTANT
export const isCoordinator = (session: { agent?: string }): boolean => session.agent === COORDINATOR
/** A task the operator made, with no agent profile. */
export const isOperator = (task: Message): boolean => task.by.actor === PRINCIPAL
/** A review-ask task the operator made. */
export const isOperatorAsk = (task: Message): boolean => label(task, "kind") === REVIEW_ASK && isOperator(task)

export const label = (task: Message, key: string): string | undefined => task.labels?.[key]
/** A label any agent can write, safe to show outside the fence: a name, or `fallback`. */
export const nameLabel = (task: Message, key: string, fallback: string): string => {
  const value = label(task, key) ?? ""
  return /^[\w.-]{1,64}$/.test(value) ? value : fallback
}
export const claimedBy = (task: Message): string => nameLabel(task, "claimed-by", "an agent")
export const epochOf = (task: Message): number => (task.task as { epoch?: number } | undefined)?.epoch ?? 0
export const holderOf = (task: Message): string | undefined => (task.task?.claim ? nameOf(task.task.claim.actor) : undefined)
/** The board's own hold kind, such as `edited` (never expires), or the blocker's own name. */
export const blockedKind = (task: Message): string | undefined => {
  const blocked = task.task?.blocked as { kind?: unknown } | null | undefined
  return typeof blocked?.kind === "string" ? blocked.kind : undefined
}

/** Ready again after its block ended: nobody takes it unasked. */
export const blockEnded = (task: Message): boolean => label(task, "block-ended") !== undefined

/** Ready again, but its last claim was never ended on purpose. */
export const ranOut = (task: Message): boolean => task.task?.state === "ready" && label(task, "claimed-by") !== undefined

/** Ready, and nothing says this agent on this machine may not take it unasked. */
export function takeable(task: Message, name: string, machine: string): boolean {
  if (task.task?.state !== "ready" || ranOut(task) || blockEnded(task)) return false
  if (task.task.for && nameOf(task.task.for) !== name) return false
  const wanted = label(task, "for-machine")
  return wanted === undefined || wanted.toLowerCase() === machine.toLowerCase()
}

/** High priority first, then the oldest. */
export const byUrgency = (a: Message, b: Message): number =>
  (RANK[label(a, "priority") ?? "normal"] ?? 1) - (RANK[label(b, "priority") ?? "normal"] ?? 1) || Number(a.id) - Number(b.id)

export const titleLine = (task: Message): string => (task.text.split("\n").find((line) => line.trim()) ?? "").trim().slice(0, 100)

export function taskLine(task: Message): string {
  const info = task.task!
  const facts = [
    `#${task.id} ${info.state}`,
    label(task, "priority") && label(task, "priority") !== "normal" ? `${label(task, "priority")} priority` : "",
    `${label(task, "hunt") ?? "?"} ${label(task, "kind") ?? "?"}${label(task, "focus") ? `/${label(task, "focus")}` : ""}`,
    info.claim ? `held by ${nameOf(info.claim.actor)} until ${info.claim.until.slice(11, 16)} UTC` : "",
    ranOut(task) ? `claim ran out (${label(task, "claimed-by")})` : "",
    blockEnded(task) ? "block ended; take it by number" : "",
    info.for ? `for ${nameOf(info.for)}` : "",
    label(task, "for-machine") ? `for machine ${label(task, "for-machine")}` : "",
    label(task, "machine") ? `on ${label(task, "machine")}` : "",
    label(task, "progress") ? `progress: ${label(task, "progress")}` : "",
  ]
  return `${facts.filter(Boolean).join("; ")} — ${titleLine(task)}`
}
