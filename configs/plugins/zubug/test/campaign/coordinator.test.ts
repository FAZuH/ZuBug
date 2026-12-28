// Moving the coordinator role between machines: the server's assignment is the
// only signal, and a lost role stops the old coordinator without touching the
// foreman or its hunts.
import { afterEach, describe, expect, test } from "bun:test"
import { cleanupAll, memoryStorage } from "../harness.ts"
import { CAMPAIGN, fakeCampaignServer, startCampaign, type CampaignServer } from "./fake.ts"

afterEach(cleanupAll)

const WITH_COORDINATOR = { ...CAMPAIGN, assignment: { coordinator: true, orchestrator: true } }
const FOREMAN_ONLY = { ...CAMPAIGN, assignment: { coordinator: false, orchestrator: true } }
const machineCap = (limit: number) => ({
  scope: "machine",
  machine: "hunt-box-1",
  budget: "subagents",
  limit,
  used: 0,
})

async function withCoordinator(
  server: CampaignServer = fakeCampaignServer(),
  options: Parameters<typeof startCampaign>[1] = {},
) {
  server.mode.campaign = WITH_COORDINATOR
  const harness = await startCampaign(server, options)
  await harness.tick()
  const coord = harness.createdSessions.find((one) => one.input.agent === "coordinator")!.id
  const foreman = harness.createdSessions.find((one) => one.input.agent === "foreman")!.id
  return { ...harness, coord, foreman }
}

describe("coordinator: false", () => {
  test("stops the coordinator root, leaves the foreman and hunts running, and refuses its turns and creates", async () => {
    const { server, coord, foreman, ...harness } = await withCoordinator()
    await harness.spawn(foreman, "ses_hunter", "hunter")
    server.mode.campaign = FOREMAN_ONLY

    await harness.tick()

    expect(harness.interrupts).toContain(coord)
    expect(harness.interrupts).not.toContain(foreman)
    expect(harness.interrupts).not.toContain("ses_hunter")
    await expect(harness.prompt(coord)).rejects.toThrow("no longer the campaign coordinator")
    await expect(harness.context(coord)).rejects.toThrow("no longer the campaign coordinator")
    await expect(harness.before(coord, "zboard_task", { action: "create", text: "x" })).rejects.toThrow(
      /no longer the campaign coordinator.*Retry/,
    )
    await expect(
      harness.before(coord, "subagent", { agent: "hunter", description: "x", prompt: "hunt" }, "call_1"),
    ).rejects.toThrow("no longer the campaign coordinator")
    expect(harness.told(coord).filter((one) => one.resume)).toEqual([])
  })

  test("stays stopped after a restart and is not recreated while false", async () => {
    const server = fakeCampaignServer()
    const storage = memoryStorage()
    const first = await withCoordinator(server, { storage })
    server.mode.campaign = FOREMAN_ONLY
    await first.tick()
    await first.stop()

    const again = await startCampaign(server, {
      storage,
      project: first.project,
      sessions: first.sessions,
      createdSessionPrefix: "r-",
    })
    await again.tick()

    expect(again.createdSessions.filter((one) => one.input.agent === "coordinator")).toEqual([])
    await expect(again.prompt(first.coord)).rejects.toThrow("no longer the campaign coordinator")
    await expect(again.before(first.coord, "zboard_task", { action: "create", text: "x" })).rejects.toThrow(
      /no longer the campaign coordinator.*Retry/,
    )
    expect(again.told(first.coord).filter((one) => one.resume)).toEqual([])
  })
})

describe("assignment null", () => {
  test.each([
    ["excluded", (server: CampaignServer) => (server.mode.limits = [machineCap(1)])],
    ["stopped", (server: CampaignServer) => server.stop({ mode: "force", interrupt: true })],
    ["no cap", (server: CampaignServer) => (server.mode.limits = [])],
  ])("when %s, suspends the coordinator and resumes it only on coordinator: true", async (_name, arrange) => {
    const { server, coord, ...harness } = await withCoordinator()
    server.mode.campaign = { ...CAMPAIGN, assignment: null }
    arrange(server)

    await harness.tick()

    expect(harness.interrupts).toContain(coord)
    await expect(harness.prompt(coord)).rejects.toThrow("no campaign assignment")
    await expect(harness.context(coord)).rejects.toThrow("no campaign assignment")
    await expect(harness.before(coord, "zboard_task", { action: "create", text: "x" })).rejects.toThrow(
      /no assignment.*Retry/,
    )
    expect(harness.told(coord).filter((one) => one.resume)).toEqual([])

    server.mode.campaign = WITH_COORDINATOR
    server.mode.stop = null
    server.mode.limits = [machineCap(1)]
    await harness.tick()

    expect(harness.told(coord).filter((one) => one.resume).length).toBeGreaterThan(0)
    await expect(harness.prompt(coord)).resolves.toBeUndefined()
    await expect(harness.before(coord, "zboard_task", { action: "create", text: "x" })).resolves.toBeUndefined()
  })

  test("a coordinator resumed after 3 idle wakes is still woken", async () => {
    const { server, coord, ...harness } = await withCoordinator()
    for (let round = 0; round < 3; round++) {
      server.mode.campaign = { ...CAMPAIGN, assignment: null }
      await harness.tick()
      server.mode.campaign = WITH_COORDINATOR
      await harness.tick()
    }
    expect(harness.told(coord).filter((one) => one.resume)).toHaveLength(3)

    server.mode.campaign = { ...CAMPAIGN, assignment: null }
    await harness.tick()
    server.mode.campaign = WITH_COORDINATOR
    await harness.tick()

    expect(harness.told(coord).filter((one) => one.resume)).toHaveLength(4)
  })

  test("a later coordinator: false stops it for good, and a later true starts a new coordinator", async () => {
    const { server, coord: first, ...harness } = await withCoordinator()
    server.mode.campaign = { ...CAMPAIGN, assignment: null }
    await harness.tick()
    server.mode.campaign = FOREMAN_ONLY
    await harness.tick()

    expect(harness.interrupts).toContain(first)
    await expect(harness.prompt(first)).rejects.toThrow("no longer the campaign coordinator")

    server.mode.campaign = WITH_COORDINATOR
    await harness.tick()

    const coordinators = harness.createdSessions.filter((one) => one.input.agent === "coordinator")
    expect(coordinators).toHaveLength(2)
    const second = coordinators[1]!.id
    expect(second).not.toBe(first)
    await expect(harness.prompt(first)).rejects.toThrow("no longer the campaign coordinator")
    await expect(harness.prompt(second)).resolves.toBeUndefined()
  })
})

describe("unhealthy check-in", () => {
  test("null assignment suspends, then coordinator: true resumes when the machine recovers in time", async () => {
    const { server, coord, ...harness } = await withCoordinator()
    server.mode.campaign = { ...CAMPAIGN, assignment: null }
    await harness.tick()

    expect(harness.interrupts).toContain(coord)
    await expect(harness.prompt(coord)).rejects.toThrow("no campaign assignment")
    expect(harness.told(coord).filter((one) => one.resume)).toEqual([])

    server.mode.campaign = WITH_COORDINATOR
    await harness.tick()

    expect(harness.told(coord).filter((one) => one.resume).length).toBeGreaterThan(0)
    await expect(harness.prompt(coord)).resolves.toBeUndefined()
  })

  test("null assignment suspends, then coordinator: false stops it for good after the move", async () => {
    const { server, coord, ...harness } = await withCoordinator()
    server.mode.campaign = { ...CAMPAIGN, assignment: null }
    await harness.tick()
    server.mode.campaign = FOREMAN_ONLY
    await harness.tick()

    expect(harness.interrupts).toContain(coord)
    await expect(harness.prompt(coord)).rejects.toThrow("no longer the campaign coordinator")
    await expect(harness.before(coord, "zboard_task", { action: "create", text: "x" })).rejects.toThrow(
      /no longer the campaign coordinator.*Retry/,
    )
    expect(harness.told(coord).filter((one) => one.resume)).toEqual([])
  })
})

describe("coordinator: true mid-campaign", () => {
  test("starts a coordinator when the machine gets the role", async () => {
    const server = fakeCampaignServer()
    server.mode.campaign = FOREMAN_ONLY
    const harness = await startCampaign(server)
    await harness.tick()
    expect(harness.createdSessions.filter((one) => one.input.agent === "coordinator")).toEqual([])

    server.mode.campaign = WITH_COORDINATOR
    await harness.tick()

    const coordinators = harness.createdSessions.filter((one) => one.input.agent === "coordinator")
    expect(coordinators).toHaveLength(1)
    expect(harness.userPrompts.some((one) => one.sessionID === coordinators[0]!.id)).toBe(true)
  })
})

describe("failed check-in", () => {
  test("keeps the last assignment and does not stop or suspend the coordinator", async () => {
    const { server, coord, ...harness } = await withCoordinator()
    server.mode.status = "down"

    await harness.tick()

    expect(harness.interrupts).toEqual([])
    await expect(harness.prompt(coord)).resolves.toBeUndefined()
    await expect(harness.before(coord, "zboard_task", { action: "create", text: "x" })).rejects.toThrow("unreachable")

    server.mode.status = "up"
    await harness.tick()
    await expect(harness.before(coord, "zboard_task", { action: "create", text: "x" })).resolves.toBeUndefined()
  })
})

describe("stale coordinator refusals", () => {
  test("a not_coordinator slot refusal is reported and does not fail the next check-in", async () => {
    const { server, coord, ...harness } = await withCoordinator()
    server.mode.slot = { granted: false, reason: "not_coordinator" }

    await expect(
      harness.before(coord, "subagent", { agent: "scout", description: "x", prompt: "hunt" }, "call_1"),
    ).rejects.toThrow("not_coordinator")

    const before = server.checkIns.length
    await harness.tick()
    expect(server.checkIns.length).toBeGreaterThan(before)
    expect(harness.errors.filter((error) => error.includes("check-in"))).toEqual([])
  })

  test("a slot refused with not_coordinator is dropped on retake", async () => {
    const { server, coord, ...harness } = await withCoordinator()
    await harness.spawn(coord, "ses_child", "scout", "call_1")
    const slot = `s-${coord}-call_1`
    expect(server.slotPuts.map((one) => one.slot)).toContain(slot)

    server.mode.goneSlots = [slot]
    server.mode.slot = { granted: false, reason: "not_coordinator" }
    await harness.tick()

    const key = [...harness.storage.data.keys()].find((one) => one.startsWith("zubug.campaign.v1:"))!
    const state = harness.storage.data.get(key) as { slots: Record<string, unknown> }
    expect(state.slots[slot]).toBeUndefined()
    expect(harness.errors.filter((error) => error.includes("check-in"))).toEqual([])
  })

  test("a 409 request refusal is handled without failing the next check-in", async () => {
    const server = fakeCampaignServer()
    const harness = await startCampaign(server)
    const foreman = await harness.foreman()
    await harness.spawn(foreman, "ses_hunter", "hunter")
    server.mode.requestFail = 409

    await expect(harness.callTool("zubug_needs_you", "ses_hunter", { detail: "Need help" })).rejects.toThrow(
      /refused the request/,
    )
    server.mode.requestFail = null
    const before = server.checkIns.length
    await harness.tick()
    expect(server.checkIns.length).toBeGreaterThan(before)
    expect(harness.errors.filter((error) => error.includes("check-in"))).toEqual([])
  })
})
