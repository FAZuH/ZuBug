// Keeping the machine's subagent cap filled, and giving up when the foreman does not.
import { afterEach, describe, expect, test } from "bun:test"
import { cleanupAll, memoryStorage } from "../harness.ts"
import { CAMPAIGN, fakeCampaignServer, startCampaign } from "./fake.ts"

afterEach(cleanupAll)

const machineCap = (limit: number, machine = "hunt-box-1") => ({
  scope: "machine",
  machine,
  budget: "subagents",
  limit,
  used: 0,
})

describe("keeping the subagent cap filled", () => {
  test("a running foreman is told to start more while slots are free", async () => {
    const server = fakeCampaignServer()
    server.mode.limits = [machineCap(2)]
    const harness = await startCampaign(server)
    const foreman = await harness.foreman()
    await harness.run(foreman)

    await harness.tick()

    expect(harness.told(foreman)).toHaveLength(1)
    expect(harness.told(foreman)[0]).toMatchObject({
      resume: false,
      text: expect.stringMatching(/start more/i),
    })
  })

  test("an idle foreman is told to continue and woken", async () => {
    const server = fakeCampaignServer()
    server.mode.limits = [machineCap(1)]
    const harness = await startCampaign(server)
    const foreman = await harness.foreman()

    await harness.tick()

    expect(harness.told(foreman)).toHaveLength(1)
    expect(harness.told(foreman)[0]).toMatchObject({
      resume: true,
      text: expect.stringContaining("Continue"),
    })
  })

  test("a new subagent resets the count and the foreman is told again after a minute", async () => {
    const server = fakeCampaignServer()
    server.mode.limits = [machineCap(2)]
    const harness = await startCampaign(server)
    const foreman = await harness.foreman()
    await harness.tick()
    expect(harness.told(foreman)).toHaveLength(1)

    await harness.spawn(foreman, "ses_hunter_1")
    await harness.tick()
    expect(harness.told(foreman)).toHaveLength(1)

    harness.clock.now += 60_000
    await harness.tick()
    expect(harness.told(foreman)).toHaveLength(2)

    await harness.spawn(foreman, "ses_hunter_2")
    await harness.tick()
    expect(harness.told(foreman)).toHaveLength(2)
  })

  test("no refill when the machine is full", async () => {
    const server = fakeCampaignServer()
    server.mode.limits = [machineCap(1)]
    const harness = await startCampaign(server)
    const foreman = await harness.foreman()
    await harness.run(foreman)
    await harness.spawn(foreman, "ses_hunter")
    harness.syntheticCalls.length = 0

    await harness.tick()

    expect(harness.told(foreman)).toEqual([])
  })

  test("a slot that carries a board task still counts toward the cap", async () => {
    const server = fakeCampaignServer()
    server.mode.limits = [machineCap(1)]
    const storage = memoryStorage()
    const first = await startCampaign(server, { storage })
    const foreman = await first.foreman()
    await first.run(foreman)
    await first.spawn(foreman, "ses_hunter")
    const key = [...storage.data.keys()].find((one) => one.startsWith("zubug.campaign.v1:"))!
    const state = storage.data.get(key) as { slots: Record<string, Record<string, unknown>> }
    Object.values(state.slots)[0]!.task = "7"
    storage.data.set(key, state)

    const again = await startCampaign(server, { storage, project: first.project, sessions: first.sessions })
    again.clock.now = first.clock.now
    again.syntheticCalls.length = 0
    await again.tick()

    expect(again.told(foreman)).toEqual([])
    const restored = (storage.data.get(key) as { slots: Record<string, { task?: string }> }).slots
    expect(Object.values(restored)[0]?.task).toBe("7")
  })

  test("no refill when a stop applies", async () => {
    const server = fakeCampaignServer()
    server.mode.limits = [machineCap(2)]
    server.stop({ mode: "soft" })
    const harness = await startCampaign(server)
    const foreman = await harness.foreman()

    await harness.tick()

    expect(harness.told(foreman)).toEqual([])
  })

  test("no refill when the server is unreachable", async () => {
    const server = fakeCampaignServer()
    server.mode.limits = [machineCap(2)]
    const harness = await startCampaign(server)
    const foreman = await harness.foreman()
    harness.syntheticCalls.length = 0
    server.mode.status = "down"

    await harness.tick()

    expect(harness.told(foreman)).toEqual([])
  })

  test("no refill when no machine cap is set", async () => {
    const server = fakeCampaignServer()
    server.mode.limits = []
    const harness = await startCampaign(server)
    const foreman = await harness.foreman()

    await harness.tick()

    expect(harness.told(foreman)).toEqual([])
  })

  test("a cap for another machine does not fill this one", async () => {
    const server = fakeCampaignServer()
    server.mode.limits = [machineCap(2, "other-box")]
    const harness = await startCampaign(server)
    const foreman = await harness.foreman()

    await harness.tick()

    expect(harness.told(foreman)).toEqual([])
  })

  test("a fleet subagent cap does not fill this machine", async () => {
    const server = fakeCampaignServer()
    server.mode.limits = [{ scope: "fleet", budget: "subagents", limit: 4, used: 0 }]
    const harness = await startCampaign(server)
    const foreman = await harness.foreman()

    await harness.tick()

    expect(harness.told(foreman)).toEqual([])
  })

  test("a slot refused with no_cap says the machine has no cap set", async () => {
    const server = fakeCampaignServer()
    server.mode.limits = []
    const harness = await startCampaign(server)
    const foreman = await harness.foreman()
    server.mode.slot = { granted: false, reason: "no_cap" }

    await expect(harness.before(foreman, "subagent", { agent: "hunter" })).rejects.toThrow(
      /no_cap.*no subagent cap set/,
    )
  })

  test("a machine with no assignment gets no refill and starts nothing new, but running subagents finish", async () => {
    const server = fakeCampaignServer()
    server.mode.limits = [machineCap(2)]
    const harness = await startCampaign(server)
    const foreman = await harness.foreman()
    await harness.spawn(foreman, "ses_hunter")
    harness.syntheticCalls.length = 0
    server.mode.campaign = { ...CAMPAIGN, assignment: null }

    await harness.tick()

    expect(harness.told(foreman)).toEqual([])
    await expect(harness.before(foreman, "subagent", { agent: "hunter" }, "call_new")).rejects.toThrow("no assignment")
    expect(harness.interrupts).toEqual([])
    await harness.context("ses_hunter")
  })

  test("gives up after repeated failures and reports a warning", async () => {
    const server = fakeCampaignServer()
    server.mode.limits = [machineCap(2)]
    const harness = await startCampaign(server)
    const foreman = await harness.foreman()

    await harness.tick()
    expect(harness.told(foreman)).toHaveLength(1)
    for (let round = 0; round < 3; round++) {
      harness.clock.now += 60_000
      await harness.tick()
    }

    expect(harness.told(foreman)).toHaveLength(3)
    await harness.tick()
    expect(harness.server.last().warnings).toEqual([
      expect.objectContaining({ kind: "gave_up", detail: expect.stringContaining("2") }),
    ])

    harness.clock.now += 60_000
    await harness.tick()
    expect(harness.told(foreman)).toHaveLength(3)
  })

  test("a new subagent resets the failure count", async () => {
    const server = fakeCampaignServer()
    server.mode.limits = [machineCap(2)]
    const harness = await startCampaign(server)
    const foreman = await harness.foreman()

    await harness.tick()
    harness.clock.now += 60_000
    await harness.tick()
    expect(harness.told(foreman)).toHaveLength(2)

    await harness.spawn(foreman, "ses_hunter_1")
    await harness.tick()
    expect(harness.told(foreman)).toHaveLength(2)

    for (let round = 0; round < 3; round++) {
      harness.clock.now += 60_000
      await harness.tick()
    }
    expect(harness.told(foreman)).toHaveLength(5)
    harness.clock.now += 60_000
    await harness.tick()
    await harness.tick()
    expect(harness.server.last().warnings).toEqual([expect.objectContaining({ kind: "gave_up" })])
  })

  test("progress does not count the nudge before it as a failure", async () => {
    const server = fakeCampaignServer()
    server.mode.limits = [machineCap(2)]
    const harness = await startCampaign(server)
    const foreman = await harness.foreman()

    await harness.tick()
    await harness.spawn(foreman, "ses_hunter_1")
    await harness.tick()
    expect(harness.told(foreman)).toHaveLength(1)

    for (let round = 0; round < 3; round++) {
      harness.clock.now += 60_000
      await harness.tick()
    }
    expect(harness.told(foreman)).toHaveLength(4)
    expect(harness.server.last().warnings).toEqual([])

    harness.clock.now += 60_000
    await harness.tick()
    expect(harness.told(foreman)).toHaveLength(4)
    await harness.tick()
    expect(harness.server.last().warnings).toEqual([
      expect.objectContaining({ kind: "gave_up", detail: expect.stringContaining("3 attempts") }),
    ])
  })

  test("a running foreman is not nudged again until its turn ends, then a failure counts", async () => {
    const server = fakeCampaignServer()
    server.mode.limits = [machineCap(2)]
    const harness = await startCampaign(server)
    const foreman = await harness.foreman()
    await harness.run(foreman)

    await harness.tick()
    expect(harness.told(foreman)).toHaveLength(1)
    harness.clock.now += 60_000
    await harness.tick()
    expect(harness.told(foreman)).toHaveLength(1)

    await harness.end(foreman)
    await harness.tick()
    expect(harness.told(foreman)).toHaveLength(2)
    expect(harness.told(foreman)[1]).toMatchObject({ resume: true })

    harness.clock.now += 60_000
    await harness.tick()
    expect(harness.told(foreman)).toHaveLength(3)
    harness.clock.now += 60_000
    await harness.tick()
    expect(harness.told(foreman)).toHaveLength(3)
    await harness.tick()
    expect(harness.server.last().warnings).toEqual([expect.objectContaining({ kind: "gave_up" })])
  })

  test("refill state survives a restart", async () => {
    const server = fakeCampaignServer()
    server.mode.limits = [machineCap(2)]
    const storage = memoryStorage()
    const first = await startCampaign(server, { storage })
    const foreman = await first.foreman()

    await first.tick()
    for (let round = 0; round < 2; round++) {
      first.clock.now += 60_000
      await first.tick()
    }
    expect(first.told(foreman)).toHaveLength(3)

    const again = await startCampaign(server, { storage, project: first.project, sessions: first.sessions })
    again.clock.now = first.clock.now
    await again.tick()
    expect(again.told(foreman)).toHaveLength(0)

    again.clock.now += 60_000
    await again.tick()
    expect(again.told(foreman)).toHaveLength(0)
    await again.tick()
    expect(server.last().warnings).toEqual([expect.objectContaining({ kind: "gave_up" })])
  })

  test("two machines keep their own numbers", async () => {
    const server = fakeCampaignServer()
    server.mode.limits = [machineCap(2, "hunt-box-1"), machineCap(1, "hunt-box-2")]
    const one = await startCampaign(server, { env: { HOSTNAME: "hunt-box-1" } })
    const foremanOne = await one.foreman("ses_orc_1")
    await one.tick()
    expect(one.told(foremanOne)).toHaveLength(1)

    const two = await startCampaign(server, { env: { HOSTNAME: "hunt-box-2" } })
    const foremanTwo = await two.foreman("ses_orc_2")
    await two.tick()
    expect(two.told(foremanTwo)).toHaveLength(1)

    await one.spawn(foremanOne, "ses_hunter_1")
    one.clock.now += 60_000
    await one.tick()
    expect(one.told(foremanOne)).toHaveLength(2)

    await two.spawn(foremanTwo, "ses_hunter_2")
    await two.tick()
    expect(two.told(foremanTwo)).toHaveLength(1)
  })
})
