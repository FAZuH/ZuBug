// Interactions between per-program memory and campaign sessions: a memory
// subagent is a normal counted descendant, needs-you parking drops its task from
// the session's programs, and reviewing agents still see no memory.
import { afterEach, describe, expect, test } from "bun:test"
import type { CampaignApi } from "../src/campaign/index.ts"
import { cleanupAll, flush, registerCleanup } from "./harness.ts"
import { boardTimeout, setLabels, startBoard, startPlugin, startProxy, taskOf, until } from "./board/world.ts"
import { CAMPAIGN, fakeCampaignServer, forgetProcess } from "./campaign/fake.ts"
import { AGENT_TOKEN, SUMMARIZER_TOKEN, startFakeOptmem, type FakeOptmem } from "./memory/fake.ts"

boardTimeout()

afterEach(cleanupAll)

const PROGRAM = "example/acme"
const OTHER = "example/beta"

const sessionMap = () =>
  new Map<string, { agent?: string; parentID?: string; model?: { id: string; providerID: string } }>([
    ["ses_orc", { agent: "foreman" }],
    ["ses_hunter", { agent: "hunter", parentID: "ses_orc", model: { id: "small-model", providerID: "fake" } }],
    ["ses_hunter2", { agent: "hunter", parentID: "ses_orc", model: { id: "small-model", providerID: "fake" } }],
    ["ses_critic", { agent: "critic", parentID: "ses_orc", model: { id: "small-model", providerID: "fake" } }],
    ["ses_review_desk", { agent: "review-desk", parentID: "ses_orc" }],
    ["ses_foreman_root", { agent: "foreman", model: { id: "small-model", providerID: "fake" } }],
    ["ses_coord_root", { agent: "coordinator", model: { id: "small-model", providerID: "fake" } }],
    ["ses_mine", { agent: "build" }],
  ])

async function world() {
  forgetProcess()
  registerCleanup(forgetProcess)
  const board = await startBoard()
  const proxy = startProxy(board)
  const optmem = startFakeOptmem()
  registerCleanup(optmem.stop)
  const server = fakeCampaignServer()
  proxy.mode.campaigns = (request) => {
    const headers = new Headers(request.headers)
    headers.set("authorization", "Bearer campaign-token-000111222")
    return server.handle(new Request(request, { headers }))
  }
  const clock = { now: Date.parse("2026-01-05T12:00:00Z") }
  let api: CampaignApi | undefined
  const plugin = await startPlugin(proxy, {
    sessions: sessionMap(),
    env: {
      ZUBUG_MEMORY_URL: optmem.url,
      ZUBUG_MEMORY_TOKEN: AGENT_TOKEN,
      ZUBUG_MEMORY_SUMMARIZER_TOKEN: SUMMARIZER_TOKEN,
    },
    campaign: {
      manual: true,
      now: () => clock.now,
      zbVersion: async () => "0.7.0",
      onStart: (started: CampaignApi) => (api = started),
    },
  })
  const tick = async (): Promise<void> => {
    await flush()
    await api!.tick()
    await api!.settled()
    await flush()
  }
  const event = async (type: string, data: Record<string, unknown>): Promise<void> => {
    plugin.emitData(type, data)
    await flush()
    await flush()
    await api?.settled()
  }
  await tick()
  api!.register("ses_orc", "orchestrator")
  for (const sessionID of ["ses_hunter", "ses_critic", "ses_review_desk"])
    await event("session.created", { sessionID, parentID: "ses_orc", agent: sessionMap().get(sessionID)!.agent })
  await tick()
  const rootOf = (sessionID: string): string => {
    let current = sessionID
    for (;;) {
      const parent = plugin.sessions.get(current)?.parentID
      if (!parent) return current
      current = parent
    }
  }
  const task = async (sessionID: string, program: string, focus: string): Promise<string> => {
    const id = await plugin.create("ses_mine", { focus })
    await setLabels(board, id, { set: { program, campaign: "c-3" } })
    if (!sessionID) return id
    const root = rootOf(sessionID)
    if (root === sessionID) {
      await plugin.task(sessionID, { action: "claim", id })
      return id
    }
    await plugin.task(root, { action: "claim", id })
    const input = { agent: plugin.sessions.get(sessionID)?.agent ?? "hunter", sessionID, prompt: `Take #${id}` }
    const callID = `call_${sessionID}_${id}`
    await plugin.executeBefore({ sessionID: root, tool: "subagent", input, id: callID })
    await plugin.executeAfter({
      sessionID: root,
      tool: "subagent",
      id: callID,
      input,
      status: "completed",
      result: { output: { sessionID } },
    })
    return id
  }
  const seed = async (program: string, text: string): Promise<void> => {
    const response = await fetch(`${optmem.url}/note/${program}`, {
      method: "POST",
      headers: { Authorization: `Bearer ${AGENT_TOKEN}`, "Content-Type": "application/json" },
      body: JSON.stringify({ text }),
    })
    expect(response.status).toBe(201)
  }
  const register = (sessionID: string, role: "coordinator" | "orchestrator"): void =>
    api!.register(sessionID, role)
  return { board, proxy, server, optmem, plugin, tick, event, task, seed, register }
}

function contextEvent() {
  return {
    system: [{ type: "text", text: "base system" }],
    tools: {
      read: { description: "read" },
      zmemory_note: {},
      zmemory_recall: {},
      zmemory_due: {},
      zmemory_summary: {},
    },
  }
}

const textOf = (system: Array<{ type?: string; text?: string }> | undefined): string =>
  (system ?? []).map((part) => part.text ?? "").join("\n")

const permission = (id: string, sessionID: string) => ({
  id,
  sessionID,
  action: "shell",
  resources: ["curl", "https://app.example.com/export"],
  source: { type: "tool", messageID: "msg_1", id: "call_mem" },
  metadata: {},
})

const questionForm = (id: string, sessionID: string) => ({
  id,
  sessionID,
  title: "Questions",
  metadata: { kind: "question" },
  fields: [
    {
      key: "q0",
      title: "Account",
      description: "Which account should be used?",
      type: "select",
      custom: false,
      options: [{ value: "test", label: "test" }],
    },
  ],
})

describe("memory subagent in a campaign", () => {
  test("it is a counted campaign session and its requests go through the campaign", async () => {
    const { board, server, plugin, tick, event, task, seed } = await world()
    await seed(PROGRAM, "The login redirects through /auth")
    await task("ses_hunter", PROGRAM, "login")
    await plugin.call("ses_hunter", "zmemory_note", { text: "First fact about the login flow" })
    await plugin.call("ses_hunter", "zmemory_note", { text: "Second fact about the session expiry" })

    const created = await until("a memory subagent session", () =>
      plugin.createdSessions.find((session) => session.input.agent === "memory"),
    )
    const childID = String(created.id)
    // A host emits session.created for the child the plugin made, then the
    // child's prompt runs a turn through the context hook.
    await event("session.created", { sessionID: childID, parentID: "ses_hunter", agent: "memory" })
    await plugin.context(childID, contextEvent())
    await tick()

    expect(server.last().sessions.find((one) => one.session === childID)).toMatchObject({
      parent: "ses_hunter",
      role: "memory",
      counts: true,
    })

    await event("permission.asked", { permission: permission("per_mem", childID) })
    expect(server.requestPuts.at(-1)?.body).toMatchObject({
      session: childID,
      kind: "permission",
      tool: "shell",
    })

    await event("form.created", { form: questionForm("frm_mem", childID) })
    expect(server.requestPuts.at(-1)?.body).toMatchObject({
      session: childID,
      kind: "question",
    })

    const parked = await task(childID, PROGRAM, "parked")
    const answer = await plugin.call(childID, "zubug_needs_you", {
      detail: "Needs the operator to open an account.",
      task: parked,
    })
    expect(answer).toContain("parked")
    expect(server.requestPuts.at(-1)?.body).toMatchObject({
      session: childID,
      kind: "needs_you",
      task: parked,
    })
    expect((await taskOf(board, parked)).message.labels["blocked-by"]).toBe(await plugin.nameOf(childID))
  })

  test("auto accept answers a memory subagent's permission once and sends no request", async () => {
    const { server, plugin, tick, event, task } = await world()
    await task("ses_hunter", PROGRAM, "login")
    await plugin.call("ses_hunter", "zmemory_note", { text: "First fact" })
    await plugin.call("ses_hunter", "zmemory_note", { text: "Second fact" })
    const created = await until("a memory subagent session", () =>
      plugin.createdSessions.find((session) => session.input.agent === "memory"),
    )
    const childID = String(created.id)
    await event("session.created", { sessionID: childID, parentID: "ses_hunter", agent: "memory" })
    await plugin.context(childID, contextEvent())

    server.mode.autoAccept = true
    await tick()
    const before = server.requestPuts.length

    await event("permission.asked", { permission: permission("per_mem_auto", childID) })

    expect(plugin.permissionReplies).toContainEqual({
      sessionID: childID,
      requestID: "per_mem_auto",
      decision: "once",
    })
    expect(server.requestPuts.length).toBe(before)
  })
})

describe("memory summary child campaign gating", () => {
  const memoryChild = (plugin: Awaited<ReturnType<typeof world>>["plugin"]) =>
    plugin.createdSessions.find((session) => session.input.agent === "memory")

  test("a stopped campaign refuses the child until a later trigger", async () => {
    const { server, plugin, tick, task } = await world()
    await task("ses_hunter", PROGRAM, "login")
    server.stop({ mode: "soft" })
    await tick()
    await plugin.call("ses_hunter", "zmemory_note", { text: "First fact" })
    await plugin.call("ses_hunter", "zmemory_note", { text: "Second fact" })
    await until("the stopped refusal", () => plugin.errors.find((error) => /no new subagent.*stop applies/.test(error)))
    expect(memoryChild(plugin)).toBeUndefined()
    expect(server.slotPuts.filter((one) => one.slot.startsWith("s-ses_hunter-memory-"))).toEqual([])

    server.mode.stop = null
    await tick()
    await plugin.idle("ses_hunter")
    const created = await until("a memory summary child after the stop lifts", () => memoryChild(plugin))
    expect(created.input.parentID).toBe("ses_hunter")
    const slot = server.slotPuts.at(-1)!
    expect(slot.slot.startsWith("s-ses_hunter-memory-")).toBe(true)
    expect(slot.body).toEqual({ campaign: "c-3", machine: "box-a", session: "ses_hunter" })
    await tick()
    expect(server.last().slots).toContain(slot.slot)
  })

  test("a slot refused at the cap waits for a later trigger", async () => {
    const { server, plugin, tick, task } = await world()
    await task("ses_hunter", PROGRAM, "login")
    server.mode.slot = { granted: false, reason: "machine_cap" }
    await plugin.call("ses_hunter", "zmemory_note", { text: "First fact" })
    await plugin.call("ses_hunter", "zmemory_note", { text: "Second fact" })
    await until("the cap refusal", () => plugin.errors.find((error) => /machine_cap/.test(error)))
    expect(memoryChild(plugin)).toBeUndefined()
    const memorySlots = () => server.slotPuts.filter((one) => one.slot.startsWith("s-ses_hunter-memory-"))
    expect(memorySlots()).toHaveLength(1)

    server.mode.slot = { granted: true }
    await plugin.idle("ses_hunter")
    await until("a memory summary child once a slot is granted", () => memoryChild(plugin))
    expect(memorySlots()).toHaveLength(2)
    const granted = memorySlots().at(-1)!.slot
    await tick()
    expect(server.last().slots).toContain(granted)
    expect(server.last().slots).not.toContain(memorySlots()[0]!.slot)
  })

  test("an unhealthy machine with no assignment refuses the child until it is healthy", async () => {
    const { server, plugin, tick, task } = await world()
    await task("ses_hunter", PROGRAM, "login")
    server.mode.campaign = { ...CAMPAIGN, assignment: null }
    await tick()
    await plugin.call("ses_hunter", "zmemory_note", { text: "First fact" })
    await plugin.call("ses_hunter", "zmemory_note", { text: "Second fact" })
    await until("the unhealthy refusal", () => plugin.errors.find((error) => /no assignment/.test(error)))
    expect(memoryChild(plugin)).toBeUndefined()
    expect(server.slotPuts.filter((one) => one.slot.startsWith("s-ses_hunter-memory-"))).toEqual([])

    server.mode.campaign = CAMPAIGN
    await tick()
    await plugin.idle("ses_hunter")
    await until("a memory summary child once healthy", () => memoryChild(plugin))
    expect(server.slotPuts.filter((one) => one.slot.startsWith("s-ses_hunter-memory-"))).toHaveLength(1)
  })

  test("the slot is freed when the memory child ends", async () => {
    const { server, plugin, tick, task } = await world()
    await task("ses_hunter", PROGRAM, "login")
    await plugin.call("ses_hunter", "zmemory_note", { text: "First fact" })
    await plugin.call("ses_hunter", "zmemory_note", { text: "Second fact" })
    const created = await until("a memory summary child", () => memoryChild(plugin))
    const slot = server.slotPuts.at(-1)!.slot
    await flush()
    await flush()
    plugin.emitData("session.execution.succeeded", { sessionID: String(created.id) })
    await until("the slot delete", () => server.slotDeletes.includes(slot))
    await tick()
    expect(server.last().slots).not.toContain(slot)
  })
})

describe("campaign root sessions and memory", () => {
  test("a foreman root session gets memory and its summary child counts under the cap", async () => {
    const { server, plugin, tick, event, task, seed, register } = await world()
    await seed(PROGRAM, "Root memory note: login redirects through /auth")
    register("ses_foreman_root", "orchestrator")
    register("ses_coord_root", "coordinator")
    await tick()
    const roots = server.last().sessions.filter((one) => one.session === "ses_foreman_root" || one.session === "ses_coord_root")
    expect(roots).toEqual(
      expect.arrayContaining([
        expect.objectContaining({ session: "ses_foreman_root", role: "orchestrator", counts: false }),
        expect.objectContaining({ session: "ses_coord_root", role: "coordinator", counts: false }),
      ]),
    )
    await task("ses_foreman_root", PROGRAM, "root-login")

    const hook = contextEvent()
    await plugin.context("ses_foreman_root", hook)
    expect(textOf(hook.system)).toContain("Root memory note: login redirects through /auth")
    expect(hook.tools.zmemory_note).toBeDefined()
    expect(hook.tools.zmemory_recall).toBeDefined()

    expect(await plugin.call("ses_foreman_root", "zmemory_note", { text: "Foreman root fact one" })).toContain(
      `in ${PROGRAM} memory`,
    )
    await plugin.call("ses_foreman_root", "zmemory_note", { text: "Foreman root fact two" })
    const created = await until("a memory summary child of the foreman root", () =>
      plugin.createdSessions.find((session) => session.input.agent === "memory"),
    )
    expect(created.input.parentID).toBe("ses_foreman_root")
    const slot = server.slotPuts.at(-1)!
    expect(slot.slot.startsWith("s-ses_foreman_root-memory-")).toBe(true)
    expect(slot.body).toEqual({ campaign: "c-3", machine: "box-a", session: "ses_foreman_root" })

    const childID = String(created.id)
    await event("session.created", { sessionID: childID, parentID: "ses_foreman_root", agent: "memory" })
    await tick()
    expect(server.last().sessions.find((one) => one.session === childID)).toMatchObject({ role: "memory", counts: true })
    expect(server.last().slots).toContain(slot.slot)
  })

  test("a coordinator root session gets no memory or memory tools", async () => {
    const { server, optmem, plugin, tick, seed, register } = await world()
    register("ses_coord_root", "coordinator")
    await tick()
    await seed(PROGRAM, "Coordinator root memory must stay hidden")
    await seed(PROGRAM, "Coordinator root note must not trigger summaries")
    const hook = contextEvent()
    await plugin.context("ses_coord_root", hook)
    expect(hook.system).toHaveLength(1)
    expect(textOf(hook.system)).not.toContain("Coordinator root memory must stay hidden")
    expect(hook.tools.zmemory_note).toBeUndefined()
    expect(hook.tools.zmemory_recall).toBeUndefined()
    expect(hook.tools.zmemory_due).toBeUndefined()
    expect(hook.tools.zmemory_summary).toBeUndefined()
    await expect(plugin.call("ses_coord_root", "zmemory_note", { text: "x" })).rejects.toThrow(/coordinator/)
    await expect(plugin.call("ses_coord_root", "zmemory_recall", {})).rejects.toThrow(/coordinator/)
    await plugin.idle("ses_coord_root")
    await flush()
    expect(plugin.createdSessions).toEqual([])
    expect(optmem.requests.some((request) => request.path.startsWith("/due/"))).toBe(false)
    expect(server.last().sessions.find((one) => one.session === "ses_coord_root")).toMatchObject({
      role: "coordinator",
      counts: false,
    })
  })
})

describe("needs-you and program memory", () => {
  test("parking the only task drops its program, and another claim gets that program's memory", async () => {
    const { board, optmem, plugin, task, seed } = await world()
    await seed(PROGRAM, "Alpha memory line")
    await seed(OTHER, "Beta memory line")
    const first = await task("ses_hunter", PROGRAM, "alpha")

    const before = contextEvent()
    await plugin.context("ses_hunter", before)
    expect(textOf(before.system)).toContain("Alpha memory line")
    expect(textOf(before.system)).not.toContain("Beta memory line")

    await plugin.call("ses_hunter", "zubug_needs_you", {
      detail: "Needs the operator for a test account.",
      task: first,
    })
    expect((await taskOf(board, first)).message.task.state).toBe("blocked")

    const parked = contextEvent()
    await plugin.context("ses_hunter", parked)
    expect(textOf(parked.system)).not.toContain("Alpha memory line")
    await expect(plugin.call("ses_hunter", "zmemory_recall", { program: PROGRAM })).rejects.toThrow(
      /no board work on program/,
    )

    await task("ses_hunter2", OTHER, "beta")
    const second = contextEvent()
    await plugin.context("ses_hunter2", second)
    expect(textOf(second.system)).toContain("Beta memory line")
    expect(textOf(second.system)).not.toContain("Alpha memory line")
    await expect(plugin.call("ses_hunter2", "zmemory_recall", { program: PROGRAM })).rejects.toThrow(
      /Its programs: example\/beta/,
    )
    const recalled = await plugin.call("ses_hunter2", "zmemory_recall", { program: OTHER })
    expect(recalled).toContain("Beta memory line")
    expect(optmem.notes(OTHER).length).toBe(1)
  })
})

describe("reviewing agents in a campaign", () => {
  test.each([
    ["ses_critic", "critic"],
    ["ses_review_desk", "review-desk"],
  ])("%s still gets no memory and no memory tools", async (sessionID, agent) => {
    const { plugin, task, seed } = await world()
    await seed(PROGRAM, "Hidden from reviewers")
    await task(sessionID, PROGRAM, agent)
    const hook = contextEvent()
    await plugin.context(sessionID, hook)
    expect(textOf(hook.system)).not.toContain("Hidden from reviewers")
    expect(hook.tools.zmemory_note).toBeUndefined()
    expect(hook.tools.zmemory_recall).toBeUndefined()
    expect(hook.tools.zmemory_due).toBeUndefined()
    expect(hook.tools.zmemory_summary).toBeUndefined()
    await expect(plugin.call(sessionID, "zmemory_recall", {})).rejects.toThrow(/reviewing/)
  })
})
