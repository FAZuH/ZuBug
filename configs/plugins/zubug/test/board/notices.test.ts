import { afterEach, describe, expect, test } from "bun:test"
import { cleanupAll, fakeAgentEvents } from "../harness.ts"
import { boardTimeout, startBoard, startPlugin, startProxy, taskOf, until, type AgentOptions, type Plugin } from "./world.ts"

boardTimeout()

afterEach(cleanupAll)

const MINUTE = 60_000

async function world(options: AgentOptions = {}) {
  const board = await startBoard()
  const proxy = startProxy(board)
  const plugin = await startPlugin(proxy, options)
  return { board, proxy, plugin }
}

/** Waits until the plugin has finished `rounds` more polls of this session. */
async function rounds(plugin: Plugin, proxy: Awaited<ReturnType<typeof world>>["proxy"], sessionID: string, count = 3) {
  const name = await plugin.nameOf(sessionID)
  const polls = () => proxy.requests.filter((one) => one.profile === name && one.path.startsWith("/me/inbox/events")).length
  const start = polls()
  await until(`${count} polls of ${name}`, () => polls() >= start + count)
}

describe("handover", () => {
  test("a waiting agent on another machine is woken, completes, and the creator gets the result", async () => {
    // Arrange: two addresses of one board, so the two plugins share no state.
    const board = await startBoard()
    const first = await startPlugin(startProxy(board))
    const second = await startPlugin(startProxy(board), { env: { HOSTNAME: "box-b" } })
    await second.call("ses_worker", "zboard_tasks", { kind: "poc-video", wake: true })

    // Act
    const id = await first.create("ses_creator")
    const offered = await second.notice("ses_worker", /new ready task/)
    await second.task("ses_worker", { action: "claim", id })
    await second.task("ses_worker", { action: "complete", id, note: "recorded as final.mp4" })

    // Assert
    expect(offered.resume).toBe(true)
    expect(offered.text).toContain(`#${id}`)
    const result = await first.notice("ses_creator", /recorded as final\.mp4/)
    expect(result.resume).toBe(true)
  })

  test("a task meant for an agent wakes it", async () => {
    const { plugin } = await world()
    const worker = await plugin.nameOf("ses_worker")

    const id = await plugin.create("ses_creator", { for: worker })

    const notice = await plugin.notice("ses_worker", /task assigned to you/)
    expect(notice.resume).toBe(true)
    expect(notice.text).toContain(`"action":"claim","id":"${id}"`)
  })
})

describe("wake for a kind", () => {
  test("one notice names all new tasks, and a task given back is announced again", async () => {
    const { proxy, plugin } = await world()
    await plugin.call("ses_worker", "zboard_tasks", { kind: "audit", wake: true })
    await plugin.prompt("ses_worker")

    const [a, b] = await Promise.all([plugin.create("ses_one", { kind: "audit", focus: "a" }), plugin.create("ses_one", { kind: "audit", focus: "b" })])
    await until("both named", () => {
      const text = plugin.told("ses_worker").map((one) => one.text).join("\n")
      return text.includes(`#${a} `) && text.includes(`#${b} `)
    })
    const before = plugin.told("ses_worker").length
    await plugin.task("ses_two", { action: "claim", id: a })
    await rounds(plugin, proxy, "ses_worker")
    await plugin.task("ses_two", { action: "release", id: a, note: "back" })

    const again = await until("announced again", () => plugin.told("ses_worker").slice(before).find((one) => one.text.includes(`#${a} `)))
    expect(again.description).toBe("1 new ready task")
  })

  test("wake: false ends it", async () => {
    const { proxy, plugin } = await world()
    await plugin.call("ses_worker", "zboard_tasks", { kind: "audit", wake: true })
    await plugin.call("ses_worker", "zboard_tasks", { kind: "audit", wake: false })

    await plugin.create("ses_one", { kind: "audit" })
    await rounds(plugin, proxy, "ses_worker", 4)

    expect(plugin.told("ses_worker")).toEqual([])
  })

  test("a subagent may not ask to be woken", async () => {
    const { plugin } = await world({ sessions: new Map([["ses_child", { agent: "hunter", parentID: "ses_parent" }]]) })

    await expect(plugin.call("ses_child", "zboard_tasks", { kind: "audit", wake: true })).rejects.toThrow(/subagent cannot be woken/)
  })

  test("at most 10 wakes without a new prompt", async () => {
    const { plugin } = await world()
    await plugin.call("ses_worker", "zboard_tasks", { kind: "audit", wake: true })
    const announce = async (index: number) => {
      const before = plugin.told("ses_worker").length
      await plugin.create("ses_one", { kind: "audit", focus: `f${index}` })
      await until(`notice ${index}`, () => plugin.told("ses_worker").length > before)
    }

    for (let index = 0; index < 12; index++) await announce(index)

    expect(plugin.told("ses_worker").filter((one) => one.resume)).toHaveLength(10)
    await plugin.prompt("ses_worker")
    await announce(12)
    expect(plugin.told("ses_worker").at(-1)!.resume).toBe(true)
  }, 20_000)
})

describe("claim warning", () => {
  test.each([
    [3600, 39 * MINUTE, 41 * MINUTE],
    // A third of a shorter lease: 20 of 60 minutes is also a third, 10 min of a 600 s lease is 200 s.
    [600, 380_000, 420_000],
  ])("a %ds lease is warned near its end and wakes the holder", async (lease, early, late) => {
    const skew = { ms: 0 }
    const { proxy, plugin } = await world({ skew })
    const id = await plugin.create("ses_one")
    await plugin.task("ses_two", { action: "claim", id, lease })

    skew.ms = early
    await rounds(plugin, proxy, "ses_two")
    const before = plugin.told("ses_two").length
    skew.ms = late
    const warning = await plugin.notice("ses_two", /is about to end/)

    expect(before).toBe(0)
    expect(warning.resume).toBe(true)
  })

  test("a running session is told without being resumed", async () => {
    const skew = { ms: 0 }
    const { plugin } = await world({ skew })
    const id = await plugin.create("ses_one")
    await plugin.task("ses_two", { action: "claim", id })
    plugin.emit("session.execution.started", "ses_two")

    skew.ms = 41 * MINUTE

    expect((await plugin.notice("ses_two", /is about to end/)).resume).toBe(false)
  })
})

describe("subagents", () => {
  const family = () =>
    new Map<string, { agent?: string; parentID?: string }>([
      ["ses_parent", { agent: "foreman" }],
      ["ses_child", { agent: "hunter", parentID: "ses_parent" }],
    ])

  test("a running subagent gets its warning itself", async () => {
    const skew = { ms: 0 }
    const { plugin } = await world({ skew, sessions: family() })
    const id = await plugin.create("ses_parent")
    plugin.emit("session.execution.started", "ses_child")
    await plugin.startChild("ses_parent", "ses_child", id)

    skew.ms = 41 * MINUTE

    expect((await plugin.notice("ses_child", /is about to end/)).resume).toBe(false)
    expect(plugin.told("ses_parent")).toEqual([])
  })

  test("after it stopped the warning stays with it, and the parent hears only when the claim expires", async () => {
    const skew = { ms: 0 }
    const { board, proxy, plugin } = await world({ skew, sessions: family() })
    const id = await plugin.create("ses_parent")
    plugin.emit("session.execution.started", "ses_child")
    await plugin.startChild("ses_parent", "ses_child", id)
    plugin.emit("session.execution.failed", "ses_child")

    skew.ms = 41 * MINUTE
    const warning = await plugin.notice("ses_child", /is about to end/)
    await rounds(plugin, proxy, "ses_parent")
    expect(warning.resume).toBe(false)
    expect(plugin.told("ses_parent").some((one) => /is about to end/.test(one.description))).toBe(false)

    skew.ms = 61 * MINUTE
    const expired = await plugin.notice("ses_parent", /ran out/)
    expect(expired.text).toContain(`#${id}`)
    const answer = await plugin.task("ses_parent", { action: "release", id, note: "the hunter died" })
    expect(answer).toContain(`Released #${id}`)
    const { message } = await taskOf(board, id)
    expect(message.task.state).toBe("ready")
    expect(message.labels["claimed-by"]).toBeUndefined()
  })

  test("a parent is not told about its own note through its stopped subagent", async () => {
    const { proxy, plugin } = await world({ sessions: family() })
    plugin.emit("session.execution.started", "ses_child")
    const id = await plugin.create("ses_parent")
    await plugin.startChild("ses_parent", "ses_child", id)
    plugin.emit("session.execution.succeeded", "ses_child")

    await plugin.task("ses_parent", { action: "release", id, note: "the hunter died" })
    await plugin.call("ses_other", "zboard_post", { reply_to: id, text: "from a third", to: [await plugin.nameOf("ses_child")] })
    await plugin.notice("ses_parent", /from a third/)
    await rounds(plugin, proxy, "ses_parent")

    expect(plugin.told("ses_parent").some((one) => one.text.includes("the hunter died"))).toBe(false)
  })

  test("another session cannot release a running claim", async () => {
    const { plugin } = await world({ sessions: family() })
    const id = await plugin.create("ses_parent")
    await plugin.startChild("ses_parent", "ses_child", id)

    await expect(plugin.task("ses_stranger", { action: "release", id, note: "mine now" })).rejects.toThrow(/holds #\d+, so only that claim/)
  })
})

describe("pause", () => {
  test("a paused agent is woken only for its claim, may renew and release, and gets the rest after resume", async () => {
    // Arrange
    const skew = { ms: 0 }
    const { proxy, plugin } = await world({ skew, events: true })
    const id = await plugin.create("ses_one")
    await plugin.prompt("ses_two")
    await plugin.task("ses_two", { action: "claim", id })
    const name = await plugin.nameOf("ses_two")
    const events = fakeAgentEvents(name)
    proxy.zb.onTool("poll_events", (args) =>
      args.agent === name ? events.handler(args) : { agent: args.agent, events: [], next_cursor: 0, latest_cursor: 0 },
    )
    events.append("control", { action: "pause" })
    await until("the pause", () => plugin.told("ses_two").some((one) => /control: pause/i.test(one.description)), 12_000)
    const gate = (tool: string, input: unknown) => plugin.executeBefore({ sessionID: "ses_two", tool, input })

    // Act
    await plugin.call("ses_one", "zboard_post", { reply_to: id, text: "news while paused", to: [name] })
    await rounds(plugin, proxy, "ses_two")
    skew.ms = 41 * MINUTE
    const warning = await plugin.notice("ses_two", /is about to end/)

    // Assert
    expect(warning.resume).toBe(true)
    expect(plugin.told("ses_two").some((one) => one.text.includes("news while paused"))).toBe(false)
    await gate("zboard_read", { id })
    await gate("zboard_tasks", {})
    await gate("zboard_inbox", {})
    await gate("zboard_task", { action: "renew", id })
    await gate("zboard_task", { action: "release", id })
    await expect(gate("zboard_task", { action: "claim", id })).rejects.toThrow(/paused/)
    await expect(gate("zboard_task", { action: "complete", id })).rejects.toThrow(/paused/)
    await expect(gate("zboard_post", { text: "x" })).rejects.toThrow(/paused/)
    events.append("control", { action: "resume" })
    const later = await until("the held news", () => plugin.told("ses_two").find((one) => one.text.includes("news while paused")), 12_000)
    expect(later.resume).toBe(true)
  }, 30_000)
})
