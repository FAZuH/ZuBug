// Creating a task under a key, so that it exists once.
import { createHash } from "node:crypto"
import { BoardError, errorMessage, messageID, plainName, type Message } from "../../lib/board.js"
import type { SessionState } from "../../lib/state.js"
import { listOf, optional, required, shaped, wholeNumber, type Input } from "./input.js"
import { LABEL_MAX } from "./labels.js"
import { actorOf } from "./names.js"
import { CHANNELS } from "./settings.js"
import { claimedBy, holderOf, listTasks, ranOut } from "./tasks.js"
import type { ToolContext } from "./tools.js"

const SLUG = /^[a-z0-9][a-z0-9._-]*$/
const MAX_PARTS = 20

export interface Key {
  hunt: string
  kind: string
  finding?: string
  focus?: string
  part?: string
  round?: number
}

export const keyOf = ({ hunt, kind, finding, focus, part, round }: Key): string =>
  [
    `${hunt}/${kind}`,
    finding ? `finding=${finding.split("/").at(-1)}` : "",
    focus ? `focus=${focus}` : "",
    part ? `part=${part}` : "",
    round ? `round=${round}` : "",
  ]
    .filter(Boolean)
    .join("/")

/** The board's id of a key, which may be longer than an id can be. */
export const idOfKey = (key: string): string => `zb-${createHash("sha256").update(key).digest("hex")}`

export const channelOf = (hunt: string): string => CHANNELS + hunt.toLowerCase().replaceAll(".", "-")

function checkKey(key: string, parts: Key): void {
  if (key.length <= LABEL_MAX) return
  const longest = (["kind", "focus", "finding"] as const)
    .map((name) => [name, parts[name]?.length ?? 0] as const)
    .sort((a, b) => b[1] - a[1])[0]!
  throw new Error(
    `The key of this task is ${key.length} characters and a label holds ${LABEL_MAX}. Shorten ${longest[0]} (${longest[1]} characters).`,
  )
}

const ENDED = new Set(["completed", "failed", "canceled"])

function existing(task: Message, round: number | undefined): string {
  const state = task.task!.state
  const holder = holderOf(task)
  const about = holder ? `, held by ${holder}` : ranOut(task) ? `, ${claimedBy(task)}'s claim ran out` : ""
  const again = !ENDED.has(state)
    ? ""
    : ` To do it again, use round: ${(round ?? 1) + 1}.${state === "failed" ? " Or use action reopen." : ""}`
  return `Task #${task.id} already exists for this key, so nothing was created: ${state}${about}.${again}`
}

export async function create(
  context: ToolContext,
  entry: SessionState,
  input: Input,
  /** A campaign session's tasks carry its campaign label. */
  campaign?: { key: string; value: string },
): Promise<{ id: string; content: string }> {
  const { watcher, lookup, front } = context
  const me = entry.name
  const tasks = watcher.tasks(entry)

  const text = required(input, "text", "what is to be done, first line as the title")
  const kind = shaped(input, "kind", SLUG, "lowercase letters, digits, - . _")
  if (!kind) throw new Error("kind is required: the sort of work, such as poc-video")
  const focus = shaped(input, "focus", /^[a-z0-9][a-z0-9._-]{0,47}$/, "a short slug of up to 48 characters")
  const finding = shaped(input, "finding", /^[^/\s]+\/[^/\s]+\/[^/\s]+$/, "<platform>/<handle>/<slug>")
  const priority = shaped(input, "priority", /^(high|normal|low)$/, "high, normal or low") ?? "normal"
  const round = wholeNumber(input, "round", 1, 999)
  const machine = optional(input.machine)
  const assignee = optional(input.for) === undefined ? undefined : plainName(input.for)
  const needs = listOf(input.needs).map(messageID)
  if (needs.length > 20) throw new Error("A task may need at most 20 others. Put some behind one task that needs them.")
  const parts = listOf(input.parts).map((part) => String(part).trim())
  if (input.parts !== undefined && (parts.length < 2 || parts.length > MAX_PARTS || parts.some((part) => !part)))
    throw new Error(`parts takes 2 to ${MAX_PARTS} texts, none of them empty`)

  const hunt = await lookup(required(input, "hunt", "the hunt this work belongs to")).catch((error: unknown) => {
    const said = errorMessage(error)
    if (!said.includes("hunt not found")) throw error
    throw new Error(
      `${said}. This hunt is not in the zb store, so nothing was created. Check the id, or register the hunt with zb's add_hunt tool before creating its tasks.`,
    )
  })
  const base: Key = { hunt: hunt.id, kind, finding, focus, round }
  const channel = channelOf(hunt.id)
  const labels = {
    ...(campaign && campaign.key !== "" ? { [campaign.key]: campaign.value } : {}),
    hunt: hunt.id,
    program: hunt.program,
    kind,
    priority,
    ...(focus ? { focus } : {}),
    ...(finding ? { finding } : {}),
    ...(machine ? { "for-machine": machine } : {}),
  }
  const keys = parts.map((_, index) => keyOf({ ...base, part: `${index + 1}-${parts.length}` }))
  for (const key of [keyOf(base), ...keys]) checkKey(key, base)

  const find = async (key: string): Promise<Message | undefined> => (await listTasks(watcher.client, me, "all", { key }))[0]
  const once = async (key: string, body: string, wanted: string[]): Promise<{ task: Message; created: boolean }> => {
    const before = await find(key)
    if (before) return { task: before, created: false }
    try {
      const { task } = await tasks.create({
        channel,
        text: body,
        for: assignee ? actorOf(assignee) : undefined,
        needs: wanted,
        labels: { ...labels, key },
        id: idOfKey(key),
      })
      return { task, created: true }
    } catch (error) {
      if (!(error instanceof BoardError && error.code === "duplicate_id")) throw error
      const found = await find(key)
      if (!found) throw error
      return { task: found, created: false }
    }
  }

  /** Refuses another number of parts than an unfinished earlier call made: its parts would be left over. */
  const checkParts = async (): Promise<void> => {
    const same = await listTasks(watcher.client, me, "all", { hunt: hunt.id, kind })
    const left = same.flatMap((task) => {
      const key = task.labels?.key ?? ""
      const count = Number(/\/part=\d+-(\d+)(?=\/|$)/.exec(key)?.[1] ?? 0)
      const ofThis = key.replace(/\/part=\d+-\d+(?=\/|$)/, "") === keyOf(base)
      return count && ofThis && count !== parts.length && task.task!.state !== "canceled" ? [{ id: task.id, count }] : []
    })
    if (left.length === 0) return
    const count = left[0]!.count
    throw new Error(
      `An earlier call for this work was made with ${count} parts and did not finish (${left.map(({ id }) => `#${id}`).join(", ")}), so nothing was created. Repeat it with ${count} parts, or cancel those first.`,
    )
  }

  const made: Array<{ task: Message; created: boolean }> = []
  // The whole is created last: once it is there, nothing else is made.
  const there = await find(keyOf(base))
  if (there) {
    for (const key of keys) {
      const task = await find(key)
      if (task) made.push({ task, created: false })
    }
  } else {
    await checkParts()
    for (const [index, key] of keys.entries()) made.push(await once(key, parts[index]!, needs))
  }
  const whole = there
    ? { task: there, created: false }
    : await once(keyOf(base), text, parts.length > 0 ? made.map(({ task }) => task.id) : needs)

  const lines = [
    whole.created
      ? `Created task #${whole.task.id} (new) in ${channel}, ${whole.task.task!.state}. You are woken by replies.`
      : existing(whole.task, round),
  ]
  if (made.length > 0)
    lines.push(`Parts: ${made.map(({ task, created }) => `#${task.id}${created ? "" : " (was there)"}`).join(", ")}.`)
  if (assignee && whole.created) {
    const known =
      Object.values(front.sessions).some((session) => session.name === assignee) ||
      (await watcher.client.find(me, [assignee])).size > 0
    lines.push(
      known
        ? `It is meant for ${assignee}, who is told.`
        : `Nobody called ${assignee} is known on the board yet. The task is meant for that name only; if it is a mistake, use action assign.`,
    )
  }
  return { id: whole.task.id, content: lines.join("\n") }
}
