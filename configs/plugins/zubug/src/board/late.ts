// What happens at a claim, and when the board says a claim is over.
import { BoardError, isOutage, nameOf, type BoardClient } from "../../lib/board.js"
import type { TaskHooks } from "../../lib/tasks.js"
import { claimedChange, writeLabels } from "./labels.js"
import { epochOf, readTask } from "./tasks.js"

/** The claim is over and somebody had the task since, or it ended. */
export class ClaimOver extends Error {
  constructor(
    readonly task: string,
    readonly holders: string[],
    readonly state: string,
  ) {
    super(
      `Your claim on #${task} is over: the task is ${state} now, and ${holders.length > 0 ? `${holders.join(", ")} had it` : "nobody else had it"}.`,
    )
  }
}

export function createClaimHooks({ client, machine, now }: { client: () => BoardClient; machine: string; now: () => number }) {
  /** By task number: what the answer of the running call must still say. */
  const warnings = new Map<string, string>()
  const released = new Set<string>()
  const expected = new Map<string, number>()

  const holdersOf = async (as: string, id: string): Promise<string[]> => {
    const { events } = await client().get<{ events: Array<{ type: string; actor: { id: string } }> }>(as, "/events", {
      re: id,
      last: 100,
    })
    return [...new Set(events.filter((event) => event.type === "task.claimed").map((event) => nameOf(event.actor.id)))].filter(
      (name) => name !== as,
    )
  }

  const taskHooks: TaskHooks = {
    async claimed({ entry, id, task }) {
      const epoch = expected.get(id)
      // Somebody claimed and left between the read and this claim.
      if (epoch !== undefined && epochOf(task) !== epoch)
        throw new ClaimOver(id, await holdersOf(entry.name, id), "claimed again")
      const warning = await writeLabels(client(), entry.name, id, claimedChange(entry.name, machine, now()))
      if (warning) warnings.set(id, warning)
    },

    async claimLost({ entry, id, verb, claim, retry }) {
      const task = await readTask(client(), entry.name, id)
      // A late release does not claim again: lib posts the note, the caller takes the name off.
      if (verb === "release") {
        released.add(id)
        return { task }
      }
      if (task.task?.state !== "ready" || epochOf(task) !== claim.epoch)
        throw new ClaimOver(id, await holdersOf(entry.name, id), task.task?.state ?? "gone")
      expected.set(id, claim.epoch + 1)
      try {
        return await retry()
      } catch (error) {
        // Another agent claimed between the read and this claim, so the board refused it.
        if (error instanceof BoardError && !isOutage(error) && !entry.claims.some((other) => other.task === id)) {
          const now = await readTask(client(), entry.name, id)
          if (now.task?.state !== "ready" || epochOf(now) !== claim.epoch)
            throw new ClaimOver(id, await holdersOf(entry.name, id), now.task?.state ?? "gone")
        }
        if (error instanceof ClaimOver) {
          const mine = entry.claims.find((other) => other.task === id)
          if (mine) {
            await client().post(entry.name, `/tasks/${id}/release`, { epoch: mine.epoch, token: mine.token })
            entry.claims = entry.claims.filter((other) => other !== mine)
          }
        }
        throw error
      } finally {
        expected.delete(id)
      }
    },
  }

  return { taskHooks, warnings, released }
}

export type ClaimHooks = ReturnType<typeof createClaimHooks>
