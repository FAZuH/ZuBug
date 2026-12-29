// The needs-you tool: a campaign session files a request and parks its task on
// the real board, keeps extending it while open, and handles Done and dismiss.
import { afterEach, describe, expect, test } from "bun:test"
import type { CampaignApi } from "../../src/campaign/index.ts"
import { cleanupAll, flush, memoryStorage } from "../harness.ts"
import { boardTimeout, onBoard, setLabels, startBoard, startPlugin, startProxy, taskOf, TOKEN } from "../board/world.ts"
import { fakeCampaignServer } from "./fake.ts"

const PROGRAM = "example/acme"

boardTimeout()

afterEach(cleanupAll)

async function setup(options: { project?: string; storage?: ReturnType<typeof memoryStorage> } = {}) {
  const board = await startBoard()
  const proxy = startProxy(board)
  const server = fakeCampaignServer()
  proxy.mode.campaigns = (request) => {
    const headers = new Headers(request.headers)
    headers.set("authorization", "Bearer campaign-token-000111222")
    return server.handle(new Request(request, { headers }))
  }
  const clock = { now: Date.parse("2026-01-05T12:00:00Z") }
  let api: CampaignApi | undefined
  const sessions = new Map<string, { agent?: string; parentID?: string }>([
    ["ses_orc", { agent: "foreman" }],
    ["ses_hunter", { agent: "hunter", parentID: "ses_orc" }],
    ["ses_desk", { agent: "review-desk", parentID: "ses_orc" }],
    ["ses_mine", { agent: "build" }],
  ])
  let plugin = await startPlugin(proxy, {
    ...(options.project ? { project: options.project } : {}),
    ...(options.storage ? { storage: options.storage } : {}),
    sessions,
    campaign: {
      manual: true,
      now: () => clock.now,
      zbVersion: async () => "9.9.9",
      onStart: (started: CampaignApi) => (api = started),
    },
  })
  const tick = async (): Promise<void> => {
    await flush()
    await api!.tick()
    await api!.settled()
    await flush()
  }
  await tick()
  api!.register("ses_orc", "orchestrator")
  if (!options.project) {
    plugin.emitData("session.created", { sessionID: "ses_hunter", parentID: "ses_orc", agent: "hunter" })
    plugin.emitData("session.created", { sessionID: "ses_desk", parentID: "ses_orc", agent: "review-desk" })
    await flush()
  }
  await tick()
  const labelledTask = async (focus: string): Promise<string> => {
    const id = await plugin.create("ses_mine", { text: "Record the proof", focus })
    await setLabels(board, id, { set: { campaign: "c-3" } })
    return id
  }
  const open = async (focus = "account"): Promise<{ id: string; card: string; request: string }> => {
    const id = await labelledTask(focus)
    await plugin.startChild("ses_orc", "ses_hunter", id)
    const card = await plugin.call("ses_hunter", "zubug_needs_you", {
      detail: "Needs a second account to continue.",
      task: id,
    })
    return { id, card, request: server.requestPuts.at(-1)!.id }
  }
  return {
    board,
    proxy,
    server,
    clock,
    tick,
    plugin,
    api: () => api,
    labelledTask,
    open,
    restarted: async (storage = memoryStorage(), project?: string) => {
      await plugin.stop()
      api = undefined
      plugin = await startPlugin(proxy, {
        project: project ?? plugin.project,
        storage,
        sessions,
        campaign: {
          manual: true,
          now: () => clock.now,
          zbVersion: async () => "9.9.9",
          onStart: (started: CampaignApi) => (api = started),
        },
      })
      return plugin
    },
  }
}

const blockUntilCalls = (proxy: { requests: Array<{ method: string; path: string }> }, task: string): number =>
  proxy.requests.filter((one) => one.path.endsWith(`/tasks/${task}/block-until`)).length

const programPosts = async (board: Awaited<ReturnType<typeof startBoard>>, program = PROGRAM): Promise<string[]> => {
  const channel = `programs/${program.toLowerCase().replaceAll(".", "-")}`
  const page = await onBoard(board, `/messages?channel=${encodeURIComponent(channel)}&limit=100`)
  return ((page.messages ?? []) as Array<{ text: string }>).map((one) => one.text)
}

describe("needs you", () => {
  test("the tool files the request, parks the task, and tells the agent to take other work", async () => {
    const { board, server, plugin, open } = await setup()

    const { id, card, request } = await open()

    expect(request).toMatch(/^r-box-a-ny_[0-9a-f]+$/)
    expect(server.requestPuts.at(-1)!.body).toMatchObject({
      campaign: "c-3",
      machine: "box-a",
      session: "ses_hunter",
      kind: "needs_you",
      detail: "Needs a second account to continue.",
      task: id,
    })
    const hunter = await plugin.nameOf("ses_hunter")
    const task = (await taskOf(board, id)).message
    expect(task.task.state).toBe("blocked")
    expect(task.labels["blocked-by"]).toBe(hunter)
    expect(card).toContain("take other work")
  })

  test("the detail's secrets are removed from the board block and task thread", async () => {
    const { board, plugin, labelledTask } = await setup()
    const id = await labelledTask("secret")
    await plugin.startChild("ses_orc", "ses_hunter", id)

    await plugin.call("ses_hunter", "zubug_needs_you", {
      detail: "Use sk-abcdefgh12345678 for the second account",
      task: id,
    })

    const thread = JSON.stringify(await taskOf(board, id))
    expect(thread).not.toContain("sk-abcdefgh12345678")
  })

  test("the task is optional", async () => {
    const { server, tick, plugin } = await setup()

    const card = await plugin.call("ses_hunter", "zubug_needs_you", { detail: "No board task here" })

    expect(card).toContain("filed")
    expect(card).not.toContain("Task #")
    expect(server.requestPuts.at(-1)!.body).not.toHaveProperty("task")
    await tick()
  })

  test("only campaign sessions with a synced server and a detail can file one", async () => {
    const { server, plugin, labelledTask } = await setup()
    const id = await labelledTask("bad")

    await expect(plugin.call("ses_mine", "zubug_needs_you", { detail: "Help", task: id })).rejects.toThrow("campaign sessions")
    await expect(plugin.call("ses_hunter", "zubug_needs_you", { detail: "  ", task: id })).rejects.toThrow("detail is required")
    expect(server.requestPuts).toEqual([])
  })

  test("a task over 16 KiB (UTF-8 bytes) is refused before anything is sent", async () => {
    const { server, plugin } = await setup()
    const task = "é".repeat(9000)

    await expect(plugin.call("ses_hunter", "zubug_needs_you", { detail: "Need help", task })).rejects.toThrow(/task.*16 KiB/)
    expect(server.requestPuts).toEqual([])
  })

  test("a server 400 rejects the tool with the reason and leaves no pending request", async () => {
    const { server, plugin, tick } = await setup()
    server.mode.requestFail = 400

    await expect(plugin.call("ses_hunter", "zubug_needs_you", { detail: "Need help" })).rejects.toThrow(/made to fail/)
    await tick()

    expect(server.requestPuts).toEqual([])
    expect(plugin.tools.has("zubug_needs_you")).toBe(true)
  })

  test("a needs-you request whose PUT response was lost is withdrawn, retrying DELETE until it works", async () => {
    const { server, plugin, tick } = await setup()
    server.mode.requestFailAfterCommit = 500
    server.mode.requestDeleteFail = 500

    await expect(plugin.call("ses_hunter", "zubug_needs_you", { detail: "Need help" })).rejects.toThrow(
      /could not be filed/,
    )
    const request = server.requestPuts.at(-1)!.id
    expect(server.openIds()).toEqual([request])
    expect(server.requestDeletes).toEqual([])
    expect(
      server.requests.filter((one) => one.method === "DELETE" && one.path === `/plugin/requests/${request}`),
    ).toHaveLength(1)

    server.mode.requestFailAfterCommit = null
    server.mode.requestDeleteFail = null
    await tick()
    await tick()

    expect(server.requestDeletes).toEqual([request])
    expect(server.openIds()).toEqual([])
  })

  test("a needs-you request whose task cannot be parked is withdrawn, retrying DELETE until it works", async () => {
    const { proxy, server, plugin, tick, labelledTask } = await setup()
    const id = await labelledTask("park-fail")
    await plugin.startChild("ses_orc", "ses_hunter", id)
    proxy.mode.failing = /^POST \/board\/api\/tasks\/\d+\/block$/
    server.mode.requestDeleteFail = 500

    await expect(plugin.call("ses_hunter", "zubug_needs_you", { detail: "Need help", task: id })).rejects.toThrow(
      /could not be parked/,
    )
    const request = server.requestPuts.at(-1)!.id
    expect(server.openIds()).toEqual([request])
    expect(server.requestDeletes).toEqual([])
    expect(
      server.requests.filter((one) => one.method === "DELETE" && one.path === `/plugin/requests/${request}`),
    ).toHaveLength(1)

    proxy.mode.failing = undefined
    server.mode.requestDeleteFail = null
    await tick()
    await tick()

    expect(server.requestDeletes).toEqual([request])
    expect(server.openIds()).toEqual([])
  })

  test("while open the task's block is extended", async () => {
    const { proxy, clock, tick, open } = await setup()
    const { id } = await open()
    const before = blockUntilCalls(proxy, id)

    clock.now += 6 * 60 * 60 * 1000 + 1
    await tick()

    expect(blockUntilCalls(proxy, id)).toBe(before + 1)
  })

  test("done reopens the task and posts the operator's message", async () => {
    const { board, server, tick, open } = await setup()
    const { id, request } = await open()
    server.mode.decisions = [
      { id: request, outcome: "done", task: id, message: "Account created: deadbolt://example-vault/example-item/password" },
    ]

    await tick()

    const task = await taskOf(board, id)
    expect(task.message.task.state).toBe("ready")
    expect(task.replies.map((one: { text: string }) => one.text).join("\n")).toContain("deadbolt://example-vault/example-item/password")
  })

  test("a restored needs-you request with no session does not try to block the task as an empty session", async () => {
    const first = await setup()
    const { id, request } = await first.open("empty-session")
    first.server.mode.openRequests = [{ id: request, kind: "needs_you", task: id }]
    const second = await first.restarted(memoryStorage())
    await first.tick()
    await second.task("ses_mine", { action: "unblock", id })
    const blocks = () => first.proxy.requests.filter((one) => one.path.endsWith(`/tasks/${id}/block`)).length
    const before = blocks()

    first.clock.now += 6 * 60 * 60 * 1000 + 1
    await first.tick()

    expect(blocks()).toBe(before)
    expect((await taskOf(first.board, id)).message.task.state).toBe("ready")
  })

  test("dismiss after a restart stays blocked and posts the message", async () => {
    const first = await setup()
    const { id, request } = await first.open("restart-dismiss")
    first.server.mode.openRequests = [{ id: request, kind: "needs_you", task: id }]
    await first.restarted(memoryStorage())
    await first.tick()
    first.server.mode.decisions = [{ id: request, outcome: "refused", task: id, message: "Dismissed after restart" }]
    await first.tick()
    const task = await taskOf(first.board, id)
    expect(task.message.task.state).toBe("blocked")
    expect(task.replies.map((one: { text: string }) => one.text).join("\n")).toContain("Dismissed after restart")
  })

  test("dismiss leaves the task blocked, posts the message, and stops extending", async () => {
    const { board, proxy, server, clock, tick, open } = await setup()
    const { id, request } = await open()
    server.mode.decisions = [
      { id: request, outcome: "refused", task: id, message: "Wrong request; use the test account." },
    ]

    await tick()

    const task = await taskOf(board, id)
    expect(task.message.task.state).toBe("blocked")
    expect(task.replies.map((one: { text: string }) => one.text).join("\n")).toContain("Wrong request; use the test account.")
    const before = blockUntilCalls(proxy, id)
    clock.now += 12 * 60 * 60 * 1000
    await tick()
    expect(blockUntilCalls(proxy, id)).toBe(before)
  })

  test("open_requests restores a parked task after a restart and extends it again", async () => {
    const first = await setup()
    const { id, request } = await first.open("restart")
    first.server.mode.openRequests = [{ id: request, kind: "needs_you", task: id }]
    const before = blockUntilCalls(first.proxy, id)

    await first.restarted(memoryStorage())
    await first.tick()

    expect(blockUntilCalls(first.proxy, id)).toBe(before + 1)
    first.server.mode.decisions = [{ id: request, outcome: "done", task: id, message: "Done after restart" }]
    await first.tick()
    expect((await taskOf(first.board, id)).message.task.state).toBe("ready")
  })
})

describe("blocked program notice", () => {
  const blocked = (texts: string[]) => texts.filter((text) => /blocked\.$/.test(text))

  test("needs_you posts the blocked automatic notice to the task's program channel", async () => {
    const { board, plugin, labelledTask } = await setup()
    const id = await labelledTask("program-block")
    await setLabels(board, id, { set: { program: PROGRAM } })
    await plugin.startChild("ses_orc", "ses_hunter", id)

    await plugin.call("ses_hunter", "zubug_needs_you", { detail: "Needs a second account.", task: id })

    expect(blocked(await programPosts(board))).toEqual([`Automatic: task #${id} (poc-video) blocked.`])
  })

  test("a task without a program label posts no blocked notice", async () => {
    const { board, plugin, labelledTask } = await setup()
    const id = await labelledTask("no-program")
    await setLabels(board, id, { unset: ["program"] })
    await plugin.startChild("ses_orc", "ses_hunter", id)

    await plugin.call("ses_hunter", "zubug_needs_you", { detail: "Needs a second account.", task: id })

    expect(blocked(await programPosts(board))).toEqual([])
  })

  test("an invalid program label posts no blocked notice", async () => {
    const { board, plugin, labelledTask } = await setup()
    const id = await labelledTask("invalid-program")
    await setLabels(board, id, { set: { program: "not-a-program" } })
    await plugin.startChild("ses_orc", "ses_hunter", id)

    await plugin.call("ses_hunter", "zubug_needs_you", { detail: "Needs a second account.", task: id })

    expect(blocked(await programPosts(board, "not-a-program"))).toEqual([])
  })

  test("a session that is not involved posts no blocked notice", async () => {
    const { board, plugin, labelledTask } = await setup()
    const id = await labelledTask("review-block")
    await setLabels(board, id, { set: { program: PROGRAM } })
    await plugin.startChild("ses_orc", "ses_desk", id)

    await plugin.call("ses_desk", "zubug_needs_you", { detail: "Needs a second account.", task: id })

    expect(blocked(await programPosts(board))).toEqual([])
  })

  test("a needs-you re-block posts the blocked notice again", async () => {
    const { board, clock, tick, plugin, labelledTask } = await setup()
    const id = await labelledTask("re-block")
    await setLabels(board, id, { set: { program: PROGRAM } })
    await plugin.startChild("ses_orc", "ses_hunter", id)
    await plugin.call("ses_hunter", "zubug_needs_you", { detail: "Needs a second account.", task: id })
    expect(blocked(await programPosts(board))).toHaveLength(1)

    await plugin.task("ses_mine", { action: "unblock", id })
    clock.now += 6 * 60 * 60 * 1000 + 1
    await tick()

    expect((await taskOf(board, id)).message.task.state).toBe("blocked")
    expect(blocked(await programPosts(board))).toHaveLength(2)
  })
})
