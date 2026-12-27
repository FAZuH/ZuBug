// What stays on a task when its claim ends: the web app reads it.
import { afterEach, expect, test } from "bun:test"
import { cleanupAll } from "../harness.ts"
import { boardTimeout, startBoard, startPlugin, startProxy, taskOf } from "./world.ts"

boardTimeout()

afterEach(cleanupAll)

async function claimed() {
  const board = await startBoard()
  const plugin = await startPlugin(startProxy(board))
  const id = await plugin.create("ses_one")
  await plugin.task("ses_one", { action: "claim", id })
  await plugin.task("ses_one", { action: "renew", id, note: "half way" })
  const labels = async () => (await taskOf(board, id)).message.labels as Record<string, string>
  return { board, plugin, id, labels }
}

test.each([
  ["release", false],
  ["block", true],
  ["complete", true],
  ["fail", true],
  ["cancel", true],
])("%s takes the name off and keeps the claim's start and machine", async (action, keepsProgress) => {
  const { plugin, id, labels } = await claimed()
  const before = await labels()

  await plugin.task("ses_one", { action, id, note: "done with it" })

  const after = await labels()
  expect(after["claimed-by"]).toBeUndefined()
  expect(after["claimed-at"]).toBe(before["claimed-at"]!)
  expect(after.machine).toBe("box-a")
  expect(after.progress).toBe(keepsProgress ? "half way" : undefined)
})

test("releasing a claim that ran out removes its progress too", async () => {
  const { board, plugin, labels } = await claimed()
  const id = await plugin.create("ses_one", { focus: "left" })
  // A ready task that still has a name is a left one.
  await fetch(`http://board/board/api/messages/${id}/labels`, {
    method: "POST",
    headers: { "x-zubug-role": "agent", "x-board-profile": "somebody", "content-type": "application/json" },
    body: JSON.stringify({ set: { "claimed-by": "somebody", "claimed-at": "2026-12-20T00:00:00Z", machine: "box-z", progress: "stuck" } }),
    unix: board.unix,
  } as RequestInit)

  await plugin.task("ses_two", { action: "release", id, note: "nobody is on it" })

  const after = (await taskOf(board, id)).message.labels
  expect(after).toMatchObject({ "claimed-at": "2026-12-20T00:00:00Z", machine: "box-z" })
  expect(after["claimed-by"]).toBeUndefined()
  expect(after.progress).toBeUndefined()
  expect(await labels()).toHaveProperty("claimed-by")
})
