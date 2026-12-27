// Campaign rules on the board: which tasks a campaign session takes, and what
// a stop does to the claims it holds. Against the board server as it ships.
import { afterEach, describe, expect, test } from "bun:test"
import type { CampaignApi } from "../../src/campaign/index.ts"
import { cleanupAll, flush } from "../harness.ts"
import { boardTimeout, HUNT, setLabels, startBoard, startPlugin, startProxy, taskOf, TOKEN } from "../board/world.ts"
import { CAMPAIGN, fakeCampaignServer, forgetProcess } from "./fake.ts"

boardTimeout()

afterEach(cleanupAll)
afterEach(forgetProcess)

async function campaign() {
  const board = await startBoard()
  const proxy = startProxy(board)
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
    campaign: { manual: true, zbVersion: async () => "0.7.0", onStart: (started: CampaignApi) => (api = started) },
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

describe("claims", () => {
  test("a task a campaign session creates carries the campaign label, and one from another session does not", async () => {
    const { board, plugin } = await campaign()

    const mine = await plugin.create("ses_hunter", { text: "Campaign work\n\nDetails.", focus: "campaign-work" })
    const own = await plugin.create("ses_mine", { text: "Own work\n\nDetails.", focus: "own-work" })

    expect((await taskOf(board, mine)).message.labels.campaign).toBe("c-3")
    expect((await taskOf(board, own)).message.labels.campaign).toBeUndefined()
  })

  test("without a campaign task label, the created task carries no campaign label", async () => {
    const { board, plugin, server, tick } = await campaign()
    server.mode.campaign = { ...CAMPAIGN, task_label: undefined }
    await tick()

    const id = await plugin.create("ses_hunter", { text: "Campaign work\n\nDetails.", focus: "campaign-work" })

    expect((await taskOf(board, id)).message.labels.campaign).toBeUndefined()
  })

  test("a campaign session claims its campaign's task by number, and no other", async () => {
    const { plugin, taskFor } = await campaign()
    const mine = await taskFor("c-3", "Labelled")
    const old = await taskFor("c-2", "Older campaign")
    const hand = await taskFor(undefined, "Hand made")

    await expect(plugin.task("ses_hunter", { action: "claim", id: old })).rejects.toThrow("not a task of your campaign")
    await expect(plugin.task("ses_hunter", { action: "claim", id: hand })).rejects.toThrow("not a task of your campaign")
    expect(await plugin.task("ses_hunter", { action: "claim", id: mine })).toContain(`You hold task #${mine}`)
  })

  test("a claim by kind takes the campaign's task only", async () => {
    const { plugin, taskFor } = await campaign()
    await taskFor(undefined, "Hand made first")
    const mine = await taskFor("c-3", "Labelled")

    expect(await plugin.task("ses_hunter", { action: "claim", kind: "poc-video" })).toContain(`You hold task #${mine}`)
    expect(await plugin.task("ses_hunter", { action: "claim", kind: "poc-video" })).toContain("No poc-video task is left")
  })

  test("an ordinary session on the same machine claims any task", async () => {
    const { plugin, taskFor } = await campaign()
    const hand = await taskFor(undefined, "Hand made")

    expect(await plugin.task("ses_mine", { action: "claim", id: hand })).toContain(`You hold task #${hand}`)
  })

  test("the coordinator may only create tasks, not claim or manage them", async () => {
    const { board, plugin, taskFor } = await campaign()
    const mine = await taskFor("c-3", "Labelled")

    for (const action of ["claim", "renew", "release", "complete", "fail", "block", "unblock", "assign"]) {
      await expect(plugin.task("ses_coord", { action, id: mine, note: "no", text: "no" })).rejects.toThrow(
        "coordinator may only create tasks",
      )
    }
    const created = await plugin.create("ses_coord", { text: "Coordinator work\n\nDetails.", focus: "coordinator-work" })
    expect((await taskOf(board, created)).message.labels.campaign).toBe("c-3")
  })

  test("a waiting campaign session is woken for the campaign's tasks only", async () => {
    const { plugin, taskFor } = await campaign()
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
    await plugin.task("ses_hunter", { action: "claim", id: mine })
    await plugin.task("ses_mine", { action: "claim", id: own })
    server.stop({ mode: "force", interrupt: true })

    await tick()

    const released = await taskOf(board, mine)
    expect(released.message.task.state).toBe("ready")
    expect(released.message.labels["claimed-by"]).toBeUndefined()
    expect(released.replies.at(-1).text).toContain("Stopped by the campaign")
    expect((await taskOf(board, own)).message.task.state).toBe("claimed")
  })

  test.each(["model", "quota"])("a %s stop keeps the claims of the stopped session", async (cause) => {
    const { board, plugin, server, tick, taskFor } = await campaign()
    const mine = await taskFor("c-3", "Labelled")
    await plugin.task("ses_hunter", { action: "claim", id: mine })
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
