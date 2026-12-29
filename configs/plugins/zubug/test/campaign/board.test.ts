// Campaign rules on the board: which tasks a campaign session takes, and what
// a stop does to the claims it holds. Against the board server as it ships.
import { afterEach, describe, expect, test } from "bun:test"
import type { CampaignApi } from "../../src/campaign/index.ts"
import { cleanupAll, flush } from "../harness.ts"
import {
  boardTimeout,
  HUNT,
  onBoard,
  setLabels,
  startBoard,
  startPlugin,
  startProxy,
  taskOf,
  TOKEN,
  until,
  type Plugin,
  type Proxy,
} from "../board/world.ts"
import { CAMPAIGN, fakeCampaignServer, forgetProcess } from "./fake.ts"

boardTimeout()

afterEach(cleanupAll)
afterEach(forgetProcess)

async function campaign(
  options: {
    skew?: { ms: number }
    permissions?: Record<string, Array<Record<string, unknown>>>
    times?: { claimMinutes: number; claimWarnMinutes: number; blockDays: number; blockWarnHours: number }
    context?: Record<string, unknown>
  } = {},
) {
  const board = await startBoard()
  const proxy = startProxy(board)
  if (options.times) proxy.mode.times = options.times
  const server = fakeCampaignServer()
  // The campaign routes take the same token as the board.
  proxy.mode.campaigns = (request) => {
    const headers = new Headers(request.headers)
    expect(headers.get("authorization")).toBe(`Bearer ${TOKEN}`)
    headers.set("authorization", "Bearer campaign-token-000111222")
    return server.handle(new Request(request, { headers }))
  }
  let api: CampaignApi | undefined
  const sessions = new Map<string, { agent?: string; parentID?: string }>([
    ["ses_orc", { agent: "foreman" }],
    ["ses_coord", { agent: "coordinator" }],
    ["ses_hunter", { agent: "hunter", parentID: "ses_orc" }],
    ["ses_mine", { agent: "build" }],
  ])
  const plugin = await startPlugin(proxy, {
    sessions,
    ...(options.skew ? { skew: options.skew } : {}),
    ...(options.permissions ? { permissions: options.permissions } : {}),
    ...(options.context ? { context: options.context } : {}),
    campaign: { manual: true, zbVersion: async () => "9.9.9", onStart: (started: CampaignApi) => (api = started) },
  })
  const tick = async (): Promise<void> => {
    await flush()
    await api!.tick()
    await api!.settled()
  }
  await tick()
  api!.register("ses_orc", "orchestrator")
  api!.register("ses_coord", "coordinator")
  /** A task, with the campaign's label or without. */
  const taskFor = async (label: string | undefined, text: string): Promise<string> => {
    const id = await plugin.create("ses_mine", { text, focus: text.toLowerCase().replaceAll(" ", "-") })
    if (label) await setLabels(board, id, { set: { campaign: label } })
    return id
  }
  return { board, proxy, server, plugin, tick, taskFor }
}

const machineCap = (limit: number, machine = "box-a") => ({
  scope: "machine",
  machine,
  budget: "subagents",
  limit,
  used: 0,
})

const PROGRAM_POSTS = "programs/example/acme"

const programPosts = async (board: Awaited<ReturnType<typeof startBoard>>): Promise<string[]> =>
  ((await onBoard(board, `/messages?channel=${encodeURIComponent(PROGRAM_POSTS)}&limit=100`)).messages ?? []).map(
    (message: { text: string }) => message.text,
  )

/** Waits until the plugin has finished `count` more polls of this session. */
async function rounds(plugin: Plugin, proxy: Proxy, sessionID: string, count = 3) {
  const name = await plugin.nameOf(sessionID)
  const polls = () => proxy.requests.filter((one) => one.profile === name && one.path.startsWith("/me/inbox/events")).length
  const start = polls()
  await until(`${count} polls of ${name}`, () => polls() >= start + count)
}

describe("claims", () => {
  test("a task a campaign session creates carries the campaign label, and one from another session does not", async () => {
    const { board, plugin } = await campaign()

    const mine = await plugin.create("ses_orc", { text: "Campaign work\n\nDetails.", focus: "campaign-work" })
    const own = await plugin.create("ses_mine", { text: "Own work\n\nDetails.", focus: "own-work" })

    expect((await taskOf(board, mine)).message.labels.campaign).toBe("c-3")
    expect((await taskOf(board, own)).message.labels.campaign).toBeUndefined()
  })

  test("without a campaign task label, the created task carries no campaign label", async () => {
    const { board, plugin, server, tick } = await campaign()
    server.mode.campaign = { ...CAMPAIGN, task_label: undefined }
    await tick()

    const id = await plugin.create("ses_orc", { text: "Campaign work\n\nDetails.", focus: "campaign-work" })

    expect((await taskOf(board, id)).message.labels.campaign).toBeUndefined()
  })

  test("a campaign session claims its campaign's task by number, and no other", async () => {
    const { plugin, taskFor } = await campaign()
    const mine = await taskFor("c-3", "Labelled")
    const old = await taskFor("c-2", "Older campaign")
    const hand = await taskFor(undefined, "Hand made")

    await expect(plugin.task("ses_orc", { action: "claim", id: old })).rejects.toThrow("not a task of your campaign")
    await expect(plugin.task("ses_orc", { action: "claim", id: hand })).rejects.toThrow("not a task of your campaign")
    expect(await plugin.task("ses_orc", { action: "claim", id: mine })).toContain(`You hold task #${mine}`)
  })

  test("a claim by kind takes the campaign's task only", async () => {
    const { plugin, taskFor } = await campaign()
    await taskFor(undefined, "Hand made first")
    const mine = await taskFor("c-3", "Labelled")

    expect(await plugin.task("ses_orc", { action: "claim", kind: "poc-video" })).toContain(`You hold task #${mine}`)
    expect(await plugin.task("ses_orc", { action: "claim", kind: "poc-video" })).toContain("No poc-video task is left")
  })

  test("an ordinary session on the same machine claims any task", async () => {
    const { plugin, taskFor } = await campaign()
    const hand = await taskFor(undefined, "Hand made")

    expect(await plugin.task("ses_mine", { action: "claim", id: hand })).toContain(`You hold task #${hand}`)
  })

  test("the coordinator may only create tasks and release ran-out ones, not claim or manage them", async () => {
    const { board, plugin, taskFor } = await campaign()
    const mine = await taskFor("c-3", "Labelled")

    for (const action of ["claim", "renew", "complete", "fail", "block", "unblock", "assign"]) {
      await expect(plugin.task("ses_coord", { action, id: mine, note: "no", text: "no" })).rejects.toThrow(
        "coordinator may only create tasks",
      )
    }
    await expect(plugin.task("ses_coord", { action: "release", id: mine, note: "no" })).rejects.toThrow(
      "only release tasks whose claim ran out",
    )
    const created = await plugin.create("ses_coord", { text: "Coordinator work\n\nDetails.", focus: "coordinator-work" })
    expect((await taskOf(board, created)).message.labels.campaign).toBe("c-3")
  })

  test("a waiting campaign session is woken for the campaign's tasks only", async () => {
    const { plugin, server, tick, taskFor } = await campaign()
    server.mode.limits = [machineCap(1)]
    await tick()
    await plugin.call("ses_orc", "zboard_tasks", { kind: "poc-video", wake: true })
    const hand = await taskFor(undefined, "Hand made")
    const mine = await taskFor("c-3", "Labelled")

    await plugin.notice("ses_orc", new RegExp(`#${mine} ${HUNT}`))

    expect(plugin.told("ses_orc").filter((one) => one.text.includes(`#${hand} `))).toEqual([])
  })
})

describe("a stop", () => {
  test("releases the claims of the stopped session and keeps those of others", async () => {
    const { board, plugin, server, tick, taskFor } = await campaign()
    const mine = await taskFor("c-3", "Labelled")
    const own = await taskFor(undefined, "Hand made")
    await plugin.task("ses_orc", { action: "claim", id: mine })
    const input = { agent: "hunter", prompt: `Take #${mine}` }
    await plugin.executeBefore({ sessionID: "ses_orc", tool: "subagent", input, id: "call_1" })
    await plugin.executeAfter({
      sessionID: "ses_orc",
      tool: "subagent",
      id: "call_1",
      input,
      status: "completed",
      result: { output: { sessionID: "ses_hunter" } },
    })
    await plugin.task("ses_mine", { action: "claim", id: own })
    server.stop({ mode: "force", interrupt: true })

    await tick()

    const released = await taskOf(board, mine)
    expect(released.message.task.state).toBe("ready")
    expect(released.message.labels["claimed-by"]).toBeUndefined()
    expect(released.replies.at(-1).text).toContain("Stopped by the campaign")
    expect((await taskOf(board, own)).message.task.state).toBe("claimed")
  })

  test("a stop posts the released automatic post to the task's program channel", async () => {
    const { board, plugin, server, tick, taskFor } = await campaign()
    const mine = await taskFor("c-3", "Labelled")
    await plugin.startChild("ses_orc", "ses_hunter", mine)
    server.stop({ mode: "force", interrupt: true })

    await tick()

    expect(await programPosts(board)).toContain(`Automatic: task #${mine} (poc-video) released.`)
  })

  test.each(["model", "quota"])("a %s stop keeps the claims of the stopped session", async (cause) => {
    const { board, plugin, server, tick, taskFor } = await campaign()
    const mine = await taskFor("c-3", "Labelled")
    await plugin.startChild("ses_orc", "ses_hunter", mine)
    server.stop({ scope: "machine", machine: "hunt-box-1", cause, mode: "force", interrupt: true })

    await tick()

    const held = await taskOf(board, mine)
    expect(held.message.task.state).toBe("claimed")
    expect(held.message.labels["claimed-by"]).toBeDefined()
  })

  test("board news for a stopped session goes to its parent and resumes only that one", async () => {
    const { plugin, server, tick } = await campaign()
    const hunter = await plugin.nameOf("ses_hunter")
    server.stop({ mode: "force", interrupt: true })
    await tick()

    await plugin.call("ses_mine", "zboard_post", { hunt: HUNT, text: "Look at this", to: [hunter] })

    const notice = await plugin.notice("ses_orc", /Look at this|mention|replied|new/i)
    expect(notice.text).toContain("which has stopped")
    expect(plugin.told("ses_hunter").filter((one) => one.resume)).toEqual([])
  })
})

describe("a claim tied to a campaign subagent", () => {
  const campaignState = (plugin: { storage: { data: Map<string, unknown> } }) => {
    const key = [...plugin.storage.data.keys()].find((one) => one.startsWith("zubug.campaign.v1:"))!
    return plugin.storage.data.get(key) as { slots: Record<string, { task?: string; child?: string }> }
  }

  test("a subagent call that names a claimed task records it on the slot, and the server never sees it", async () => {
    const { plugin, server, tick, taskFor } = await campaign()
    const id = await taskFor("c-3", "Labelled")
    await plugin.task("ses_orc", { action: "claim", id })
    const input = { agent: "hunter", prompt: `Take #${id}` }
    await plugin.executeBefore({ sessionID: "ses_orc", tool: "subagent", input, id: "call_1" })
    await plugin.executeAfter({
      sessionID: "ses_orc",
      tool: "subagent",
      id: "call_1",
      input,
      status: "completed",
      result: { output: { sessionID: "ses_hunter" } },
    })
    await tick()

    expect(campaignState(plugin).slots["s-ses_orc-call_1"]?.task).toBe(id)
    expect(server.slotPuts[0]!.body).not.toHaveProperty("task")
  })

  test("a refused slot releases the pending claim quietly", async () => {
    const { board, plugin, server, taskFor } = await campaign()
    server.mode.slot = { granted: false, reason: "machine_cap" }
    const id = await taskFor("c-3", "Labelled")
    await plugin.task("ses_orc", { action: "claim", id })
    const input = { agent: "hunter", prompt: `Take #${id}` }

    await expect(
      plugin.executeBefore({ sessionID: "ses_orc", tool: "subagent", input, id: "call_1" }),
    ).rejects.toThrow("machine_cap")

    const { message, replies } = await taskOf(board, id)
    expect(message.task.state).toBe("ready")
    expect(message.labels["claimed-by"]).toBeUndefined()
    expect(replies).toEqual([])
    await expect(plugin.task("ses_orc", { action: "renew", id })).rejects.toThrow(`does not hold task #${id}`)
  })

  test("the slot is freed when the child ends, and the parent keeps the claim", async () => {
    const { board, plugin, server, tick, taskFor } = await campaign()
    const id = await taskFor("c-3", "Labelled")
    await plugin.startChild("ses_orc", "ses_hunter", id)
    await tick()

    plugin.emit("session.execution.succeeded", "ses_hunter")
    await tick()

    expect(server.slotDeletes).toContain("s-ses_orc-call_ses_hunter")
    expect((await taskOf(board, id)).message.task.state).toBe("claimed")
    expect(await plugin.task("ses_orc", { action: "complete", id, note: "done" })).toContain(`Completed #${id}`)
  })

  test("a tied claim is renewed while the child runs, and not while it is idle", async () => {
    const skew = { ms: 0 }
    const { board, plugin, proxy, taskFor } = await campaign({
      skew,
      times: { claimMinutes: 10, claimWarnMinutes: 5, blockDays: 3, blockWarnHours: 24 },
    })
    const id = await taskFor("c-3", "Labelled")
    await plugin.startChild("ses_orc", "ses_hunter", id, "call_hunter", 600)
    const hunter = await plugin.nameOf("ses_hunter")
    const polls = () =>
      proxy.requests.filter((one) => one.profile === hunter && one.path.startsWith("/me/inbox/events")).length
    const rounds = async (count = 3) => {
      const start = polls()
      await until(`${count} polls of ${hunter}`, () => polls() >= start + count)
    }
    const before = (await taskOf(board, id)).message.task.claim.until as string

    skew.ms = 6 * 60_000
    await rounds()
    expect((await taskOf(board, id)).message.task.claim.until).toBe(before)

    plugin.emit("session.execution.started", "ses_hunter")
    await until("the claim renewed while running", async () => {
      const now = (await taskOf(board, id)).message.task.claim.until as string
      return Date.parse(now) > Date.parse(before)
    })
  })

  test("a tied claim is renewed while the child waits for an operator answer", async () => {
    const skew = { ms: 0 }
    const { board, plugin, taskFor } = await campaign({
      skew,
      times: { claimMinutes: 10, claimWarnMinutes: 5, blockDays: 3, blockWarnHours: 24 },
    })
    const id = await taskFor("c-3", "Labelled")
    await plugin.startChild("ses_orc", "ses_hunter", id, "call_hunter", 600)
    const before = (await taskOf(board, id)).message.task.claim.until as string

    skew.ms = 6 * 60_000
    plugin.emitData("permission.asked", {
      id: "per_1",
      sessionID: "ses_hunter",
      action: "shell",
      resources: ["curl", "https://app.example.com/export"],
      source: { type: "tool", messageID: "msg_1", id: "call_1" },
      metadata: {},
    })
    await flush()

    await until("the claim renewed while waiting", async () => {
      const now = (await taskOf(board, id)).message.task.claim.until as string
      return Date.parse(now) > Date.parse(before)
    })
  })
})

describe("task wakes and slots", () => {
  const readyWakes = (plugin: Plugin, sessionID: string) =>
    plugin.told(sessionID).filter((one) => /new ready task/.test(one.description))

  test("a campaign session is not woken for ready tasks while the machine has no cap, and hears them once a cap is set", async () => {
    const { plugin, proxy, server, tick, taskFor } = await campaign()
    await plugin.call("ses_orc", "zboard_tasks", { kind: "poc-video", wake: true })
    const id = await taskFor("c-3", "Labelled")

    await rounds(plugin, proxy, "ses_orc")
    expect(readyWakes(plugin, "ses_orc")).toEqual([])

    server.mode.limits = [machineCap(1)]
    await tick()

    const notice = await plugin.notice("ses_orc", /new ready task/)
    expect(notice.text).toContain(`#${id}`)
    expect(notice.resume).toBe(true)
  })

  test("a campaign session is not woken when the cap is reached, and hears tasks still ready once a slot frees", async () => {
    const { plugin, proxy, server, tick, taskFor } = await campaign()
    server.mode.limits = [machineCap(1)]
    await tick()
    const input = { agent: "hunter", prompt: "hunt" }
    await plugin.executeBefore({ sessionID: "ses_orc", tool: "subagent", input, id: "call_1" })
    await plugin.call("ses_orc", "zboard_tasks", { kind: "poc-video", wake: true })
    const id = await taskFor("c-3", "Labelled")

    await rounds(plugin, proxy, "ses_orc")
    expect(readyWakes(plugin, "ses_orc")).toEqual([])

    await plugin.executeAfter({ sessionID: "ses_orc", tool: "subagent", id: "call_1", input, status: "failed" })

    const notice = await plugin.notice("ses_orc", /new ready task/)
    expect(notice.text).toContain(`#${id}`)
  })

  test("a held wake names only tasks still ready when a slot frees", async () => {
    const { plugin, proxy, server, tick, taskFor } = await campaign()
    await plugin.call("ses_orc", "zboard_tasks", { kind: "poc-video", wake: true })
    const taken = await taskFor("c-3", "Taken")
    const left = await taskFor("c-3", "Left")

    await rounds(plugin, proxy, "ses_orc")
    expect(readyWakes(plugin, "ses_orc")).toEqual([])

    await plugin.task("ses_mine", { action: "claim", id: taken })
    server.mode.limits = [machineCap(1)]
    await tick()

    const notice = await plugin.notice("ses_orc", /new ready task/)
    expect(notice.text).toContain(`#${left}`)
    expect(notice.text).not.toContain(`#${taken}`)
  })

  test("a non-campaign session is woken for ready tasks even with no slot", async () => {
    const { plugin, taskFor } = await campaign()
    await plugin.call("ses_mine", "zboard_tasks", { kind: "poc-video", wake: true })
    const id = await taskFor(undefined, "Hand made")

    const notice = await plugin.notice("ses_mine", /new ready task/)
    expect(notice.text).toContain(`#${id}`)
  })
})

describe("coordinator ready-task wake", () => {
  const agents = { agent: { list: async () => ({ data: [{ id: "coordinator" }, { id: "foreman" }] }) } }
  const withCoordinator = async () => {
    const ctx = await campaign({ context: agents })
    ctx.server.mode.campaign = { ...CAMPAIGN, assignment: { coordinator: true, orchestrator: false } }
    await ctx.tick()
    const coord = ctx.plugin.createdSessions.find((one) => one.input.agent === "coordinator")!.id
    return { ...ctx, coord }
  }

  test("wakes the coordinator once when ready tasks drop below the cap, and again only after they rise", async () => {
    const { plugin, server, tick, taskFor, coord } = await withCoordinator()
    server.mode.limits = [machineCap(2)]
    await tick()
    const t1 = await taskFor("c-3", "One")
    const t2 = await taskFor("c-3", "Two")
    await tick()
    expect(plugin.told(coord).filter((one) => one.resume)).toEqual([])

    await plugin.task("ses_mine", { action: "claim", id: t1 })
    await tick()
    expect(plugin.told(coord).filter((one) => one.resume)).toHaveLength(1)

    await plugin.task("ses_mine", { action: "claim", id: t2 })
    await tick()
    expect(plugin.told(coord).filter((one) => one.resume)).toHaveLength(1)

    const t3 = await taskFor("c-3", "Three")
    await tick()
    await plugin.task("ses_mine", { action: "claim", id: t3 })
    await tick()
    expect(plugin.told(coord).filter((one) => one.resume)).toHaveLength(2)
  })

  test("wakes on the first drop even when the coordinator never created cap tasks", async () => {
    const { plugin, server, tick, taskFor, coord } = await withCoordinator()
    server.mode.limits = [machineCap(2)]
    const t1 = await taskFor("c-3", "One")
    await tick()
    expect(plugin.told(coord).filter((one) => one.resume)).toEqual([])

    await plugin.task("ses_mine", { action: "claim", id: t1 })
    await tick()
    expect(plugin.told(coord).filter((one) => one.resume)).toHaveLength(1)
  })

  test("does not wake without a cap or without a free slot", async () => {
    const { plugin, server, tick, taskFor, coord } = await withCoordinator()
    const t1 = await taskFor("c-3", "One")
    await tick()
    await plugin.task("ses_mine", { action: "claim", id: t1 })
    await tick()
    expect(plugin.told(coord).filter((one) => one.resume)).toEqual([])

    server.mode.limits = [machineCap(1)]
    await plugin.executeBefore({ sessionID: "ses_orc", tool: "subagent", input: { agent: "hunter" }, id: "call_slot" })
    const t2 = await taskFor("c-3", "Two")
    await tick()
    await plugin.task("ses_mine", { action: "claim", id: t2 })
    await tick()
    expect(plugin.told(coord).filter((one) => one.resume)).toEqual([])
  })

  test("does not wake while the campaign is stopped or the server is unreachable", async () => {
    const { plugin, server, tick, taskFor, coord } = await withCoordinator()
    server.mode.limits = [machineCap(2)]
    const t1 = await taskFor("c-3", "One")
    await tick()
    server.stop({ mode: "force", interrupt: true })
    await tick()
    await plugin.task("ses_mine", { action: "claim", id: t1 })
    await tick()
    expect(plugin.told(coord).filter((one) => one.resume)).toEqual([])

    server.mode.stop = null
    server.mode.status = "down"
    await tick()
    expect(plugin.told(coord).filter((one) => one.resume)).toEqual([])
  })
})

describe("coordinator releasing ran-out tasks", () => {
  test("releases a ran-out campaign task so a foreman can claim it", async () => {
    const { board, plugin } = await campaign()
    const id = await plugin.create("ses_coord", { text: "Left work\n\nDetails.", focus: "left-work" })
    await setLabels(board, id, {
      set: { "claimed-by": "somebody", "claimed-at": "2026-12-20T00:00:00Z", machine: "box-z" },
    })

    const answer = await plugin.task("ses_coord", { action: "release", id, note: "left" })

    expect(answer).toContain(`Released #${id}`)
    expect((await taskOf(board, id)).message.labels["claimed-by"]).toBeUndefined()
    const claimed = await plugin.task("ses_orc", { action: "claim", kind: "poc-video" })
    expect(claimed).toContain(`You hold task #${id}`)
  })

  test("does not release a live claim or another campaign's task", async () => {
    const { board, plugin, taskFor } = await campaign()
    const live = await taskFor("c-3", "Live")
    await plugin.task("ses_mine", { action: "claim", id: live })
    await expect(plugin.task("ses_coord", { action: "release", id: live, note: "no" })).rejects.toThrow(
      "only release tasks whose claim ran out",
    )

    const other = await taskFor("c-2", "Other")
    await setLabels(board, other, {
      set: { "claimed-by": "somebody", "claimed-at": "2026-12-20T00:00:00Z", machine: "box-z" },
    })
    await expect(plugin.task("ses_coord", { action: "release", id: other, note: "no" })).rejects.toThrow(
      "not a task of your campaign",
    )
  })

  test("the coordinator's left-task notice tells it to release", async () => {
    const { board, plugin } = await campaign()
    const id = await plugin.create("ses_coord", { text: "Left work\n\nDetails.", focus: "left-work" })
    await setLabels(board, id, {
      set: { "claimed-by": "somebody", "claimed-at": "2026-12-20T00:00:00Z", machine: "box-z" },
    })

    const notice = await plugin.notice("ses_coord", new RegExp(`#${id}: `))

    expect(notice.text).toContain("Release it (zboard_task action release with a note)")
    expect(notice.text).not.toContain("Nobody gets it unasked")
  })
})

describe("program channel posting", () => {
  const PROGRAM = "example-platform/example-program"

  test.each([
    ["foreman", "ses_orc"],
    ["coordinator", "ses_coord"],
  ])("a campaign %s posts to its campaign's program channel without a task", async (_role, sessionID) => {
    const { plugin } = await campaign()

    expect(await plugin.call(sessionID, "zboard_post", { program: PROGRAM, text: "campaign state" })).toContain("Posted #")
  })

  test("a campaign root cannot post to another program's channel", async () => {
    const { plugin } = await campaign()

    await expect(plugin.call("ses_orc", "zboard_post", { program: "example/other", text: "state" })).rejects.toThrow(/hold/)
  })

  test("a non-campaign session and a hunter without that program's task are still refused", async () => {
    const { plugin, taskFor } = await campaign()
    const id = await taskFor("c-3", "Labelled")
    await plugin.startChild("ses_orc", "ses_hunter", id)

    await expect(plugin.call("ses_mine", "zboard_post", { program: PROGRAM, text: "state" })).rejects.toThrow(/hold/)
    await expect(plugin.call("ses_hunter", "zboard_post", { program: PROGRAM, text: "state" })).rejects.toThrow(
      /task thread or its program channel/,
    )
  })
})

describe("campaign wake limit", () => {
  const readyWakes = (plugin: Plugin, sessionID: string) =>
    plugin.told(sessionID).filter((one) => one.resume && /new ready task/.test(one.description))

  test("a campaign session woken 3 times without work is not woken again and reports woken_without_work", async () => {
    const { plugin, server, tick, taskFor } = await campaign()
    server.mode.limits = [machineCap(1)]
    await tick()
    await plugin.call("ses_orc", "zboard_tasks", { kind: "poc-video", wake: true })
    for (let index = 0; index < 3; index++) {
      const id = await taskFor("c-3", `Task ${index}`)
      await plugin.notice("ses_orc", new RegExp(`#${id} `))
    }
    expect(readyWakes(plugin, "ses_orc")).toHaveLength(3)

    const fourth = await taskFor("c-3", "Task 3")
    await plugin.notice("ses_orc", new RegExp(`#${fourth} `))
    expect(plugin.told("ses_orc").at(-1)!.resume).toBe(false)

    await tick()
    expect(server.last().warnings).toContainEqual(
      expect.objectContaining({ kind: "woken_without_work", session: "ses_orc" }),
    )
  })

  test("work resets the count", async () => {
    const { plugin, server, tick, taskFor } = await campaign()
    server.mode.limits = [machineCap(1)]
    await tick()
    await plugin.call("ses_orc", "zboard_tasks", { kind: "poc-video", wake: true })
    for (let index = 0; index < 2; index++) {
      const id = await taskFor("c-3", `Task ${index}`)
      await plugin.notice("ses_orc", new RegExp(`#${id} `))
    }
    const work = await taskFor("c-3", "Work")
    await plugin.task("ses_orc", { action: "claim", id: work })
    const next = await taskFor("c-3", "Next")
    await plugin.notice("ses_orc", new RegExp(`#${next} `))
    expect(plugin.told("ses_orc").at(-1)!.resume).toBe(true)
  })

  test("a user prompt resets the count", async () => {
    const { plugin, server, tick, taskFor } = await campaign()
    server.mode.limits = [machineCap(1)]
    await tick()
    await plugin.call("ses_orc", "zboard_tasks", { kind: "poc-video", wake: true })
    for (let index = 0; index < 3; index++) {
      const id = await taskFor("c-3", `Task ${index}`)
      await plugin.notice("ses_orc", new RegExp(`#${id} `))
    }
    await plugin.prompt("ses_orc")
    const next = await taskFor("c-3", "Next")
    await plugin.notice("ses_orc", new RegExp(`#${next} `))
    expect(plugin.told("ses_orc").at(-1)!.resume).toBe(true)
  })

  test("a foreman woken 3 times without work is still told when the stop is lifted", async () => {
    const { plugin, server, tick, taskFor } = await campaign()
    server.mode.limits = [machineCap(1)]
    await tick()
    await plugin.call("ses_orc", "zboard_tasks", { kind: "poc-video", wake: true })
    for (let index = 0; index < 3; index++) {
      const id = await taskFor("c-3", `Task ${index}`)
      await plugin.notice("ses_orc", new RegExp(`#${id} `))
    }
    server.stop({ mode: "force", interrupt: true })
    await tick()
    server.mode.stop = null
    await tick()

    const lifted = plugin.told("ses_orc").filter((one) => /stop is lifted/.test(one.text))
    expect(lifted).toEqual([expect.objectContaining({ resume: true })])
  })
})
