// What happens after a lease ends. The board's clock is real and a lease is 30 s
// at least, so one world with all the claims is set up once and waited out.
import { afterAll, beforeAll, describe, expect, test } from "bun:test"
import { cleanupAll } from "../harness.ts"
import { boardTimeout, onBoard, startBoard, startPlugin, startProxy, taskOf, until, type BoardServer, type Plugin, type Proxy } from "./world.ts"

boardTimeout()

let board: BoardServer
let proxy: Proxy
let plugin: Plugin
let holder: string
let child: string
const ids: Record<string, string> = {}
const cases = ["saved", "released", "taken", "completed", "lateRelease", "freed", "excluded", "renewed", "lostReply", "lostRead", "long", "raced", "racedHeld"] as const

beforeAll(async () => {
  board = await startBoard()
  proxy = startProxy(board)
  plugin = await startPlugin(proxy, { sessions: new Map([["ses_child", { agent: "hunter", parentID: "ses_parent" }]]) })
  for (const name of cases) {
    ids[name] = await plugin.create("ses_creator", { kind: name.toLowerCase() })
    await plugin.task("ses_holder", { action: "claim", id: ids[name], lease: 30 })
  }
  plugin.emit("session.execution.started", "ses_child")
  ids.left = await plugin.create("ses_creator", { kind: "left" })
  await plugin.startChild("ses_parent", "ses_child", ids.left, "call_left", 30)
  child = await plugin.nameOf("ses_child")
  plugin.emit("session.execution.succeeded", "ses_child")
  holder = await plugin.nameOf("ses_holder")
  await Bun.sleep(31_000)
}, 60_000)

afterAll(cleanupAll)

const state = async (id: string) => (await taskOf(board, id)).message.task.state
const replies = async (id: string) => ((await taskOf(board, id)).replies as Array<{ text: string }>).map((one) => one.text).join("\n")

describe("a claim that ran out", () => {
  test("its creator is told once, with the holder's name, and is woken", async () => {
    const notice = await plugin.notice("ses_creator", new RegExp(`#${ids.excluded}: `))
    await Bun.sleep(150)

    expect(notice.text).toContain(`${holder}'s claim ran out`)
    expect(notice.resume).toBe(true)
    expect(plugin.told("ses_creator").filter((one) => one.text.includes(`#${ids.excluded}: `))).toHaveLength(1)
  })

  test("the holder is told without being woken", async () => {
    const notice = await plugin.notice("ses_holder", new RegExp(`Claim on #${ids.excluded} ran out`))

    expect(notice.resume).toBe(false)
  })

  test("it is listed as ran out, and nobody gets it by kind", async () => {
    const listed = await plugin.call("ses_other", "zboard_tasks", { kind: "excluded" })
    const claimed = await plugin.task("ses_other", { action: "claim", kind: "excluded" })

    expect(listed).toContain(`claim ran out (${holder})`)
    expect(claimed).toContain(`take them only by number: #${ids.excluded} (${holder})`)
  })

  test("a late result is saved when nobody had the task in between", async () => {
    const answer = await plugin.task("ses_holder", { action: "complete", id: ids.saved, note: "late but whole" })

    expect(answer).toContain(`Completed #${ids.saved}`)
    expect((await taskOf(board, ids.saved!)).message.task).toMatchObject({ state: "completed", result: "late but whole" })
    expect((await taskOf(board, ids.saved!)).message.labels["claimed-by"]).toBeUndefined()
  })

  test("a late renew claims it again", async () => {
    await plugin.task("ses_holder", { action: "renew", id: ids.renewed })

    expect(await state(ids.renewed!)).toBe("claimed")
  })

  test.each([
    ["released", { action: "release" }, "ready"],
    ["taken", undefined, "claimed"],
    ["completed", { action: "complete" }, "completed"],
  ] as const)("when another agent %s it since, the result becomes a reply and the task stays", async (name, then, after) => {
    const id = ids[name]!
    await plugin.task("ses_second", { action: "claim", id })
    if (then) await plugin.task("ses_second", { ...then, id, note: "by the second" })
    const second = await plugin.nameOf("ses_second")
    const epoch = (await taskOf(board, id)).message.task.epoch

    const answer = await plugin.task("ses_holder", { action: "complete", id, note: `late result for ${name}` })

    expect(answer).toContain(`${second} had it`)
    expect(answer).toContain("Nothing on the task was changed")
    expect(await state(id)).toBe(after)
    // Nothing was claimed again to find that out.
    expect((await taskOf(board, id)).message.task.epoch).toBe(epoch)
    expect(await replies(id)).toContain(`Late result, the task is not changed. late result for ${name}`)
  })

  test("a late release takes the name off and posts the note without claiming", async () => {
    const id = ids.lateRelease!
    const epoch = (await taskOf(board, id)).message.task.epoch

    const answer = await plugin.task("ses_holder", { action: "release", id, note: "stopped at step 2" })

    const { message } = await taskOf(board, id)
    expect(answer).toContain("had already run out; your note is posted")
    expect(message.task).toMatchObject({ state: "ready", epoch })
    expect(message.labels["claimed-by"]).toBeUndefined()
    expect(await replies(id)).toContain("Released. stopped at step 2")
  })

  /** Another agent completes the task, so that the holder's result can only be a reply. */
  const taken = async (id: string) => {
    await plugin.task("ses_second", { action: "claim", id })
    await plugin.task("ses_second", { action: "complete", id, note: "by the second" })
  }
  const complete = (id: string, note: string) => plugin.task("ses_holder", { action: "complete", id, note })

  test.each([
    ["lostReply", /POST \/board\/api\/messages$/],
    ["lostRead", /GET \/board\/api\/events$/],
  ] as const)("a board that drops during a late finish loses nothing (%s)", async (name, dropped) => {
    const id = ids[name]!
    await taken(id)

    proxy.mode.failing = dropped
    const first = await complete(id, `result of ${name}`).catch((error: Error) => error.message)
    proxy.mode.failing = undefined
    const again = await complete(id, `result of ${name}`)

    expect(first).toContain("Do not redo the work")
    expect(again).toContain("your note is posted")
    expect(await replies(id)).toContain(`result of ${name}`)
  })

  test("a late note as long as a post can be is kept whole", async () => {
    const id = ids.long!
    await taken(id)
    const note = `start ${"x".repeat(9_980)} end`

    const answer = await complete(id, note)

    expect(answer).toContain("your note is posted")
    expect(await replies(id)).toContain("start x")
    expect(await replies(id)).toContain("x end")
  })

  /** Another agent claims between the plugin's read and its claim. */
  const race = (id: string, then: (claim: { epoch: number; token: string }) => Promise<unknown>) => {
    const send = (path: string, body: unknown) =>
      fetch(`http://board/board/api${path}`, {
        method: "POST",
        headers: { "x-zubug-role": "agent", "x-board-profile": "faster", "content-type": "application/json" },
        body: JSON.stringify(body),
        unix: board.unix,
      } as RequestInit)
    proxy.mode.before = async (method, path) => {
      if (method !== "POST" || path !== `/tasks/${id}/claim`) return
      proxy.mode.before = undefined
      const answer = (await (await send(path, { lease: 60 })).json()) as { claim: { epoch: number; token: string } }
      await then(answer.claim)
    }
  }

  test.each([
    ["raced", "ready", true],
    ["racedHeld", "claimed", false],
  ] as const)("a claim that lost the race keeps the result (%s)", async (name, after, leaves) => {
    const id = ids[name]!
    race(id, async (claim) => {
      if (!leaves) return
      await fetch(`http://board/board/api/tasks/${id}/release`, {
        method: "POST",
        headers: { "x-zubug-role": "agent", "x-board-profile": "faster", "content-type": "application/json" },
        body: JSON.stringify({ epoch: claim.epoch, token: claim.token }),
        unix: board.unix,
      } as RequestInit)
    })

    const answer = await complete(id, `result of ${name}`)

    expect(answer).toContain("faster had it")
    expect(await state(id)).toBe(after)
    expect(await replies(id)).toContain(`result of ${name}`)
  })

  test("a late result is saved after the session left the watcher", async () => {
    const id = ids.left!
    const polled = async () => {
      const start = proxy.requests.length
      await Bun.sleep(200)
      return proxy.requests.slice(start).some((one) => one.profile === child && one.path.startsWith("/me/inbox"))
    }
    await until("the subagent left", async () => !(await polled()), 10_000)

    const answer = await plugin.task("ses_parent", { action: "complete", id, note: "after leaving" })

    expect(answer).toContain(`Completed #${id}`)
    expect((await taskOf(board, id)).message.task).toMatchObject({ state: "completed", result: "after leaving" })
  }, 20_000)

  test("anybody can release it, which takes the name off", async () => {
    const answer = await plugin.task("ses_creator", { action: "release", id: ids.freed, note: "that session is gone" })

    expect(answer).toContain(`${holder}'s claim had run out`)
    expect((await taskOf(board, ids.freed!)).message.labels["claimed-by"]).toBeUndefined()
    await until("claimable by kind again", async () =>
      (await plugin.task("ses_third", { action: "claim", kind: "freed" })).startsWith("You hold"),
    )
  })
})
