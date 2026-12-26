// Campaign sessions: created and briefed once per campaign from the check-in
// assignment, and never again after a restart.
import { afterEach, describe, expect, test } from "bun:test"
import { cleanupAll, memoryStorage } from "../harness.ts"
import { CAMPAIGN, fakeCampaignServer, startCampaign } from "./fake.ts"

afterEach(cleanupAll)

const ASSIGNED = { ...CAMPAIGN, assignment: { coordinator: true, orchestrator: true } }
const ROLES = ["coordinator", "orchestrator"]

const briefed = (text: unknown, label = "campaign=c-3"): void => {
  for (const part of ["example-platform/example-program", "Look at the export features.", "app.example.com", label]) {
    expect(String(text)).toContain(part)
  }
}

describe("assignment", () => {
  test("creates and briefs the coordinator and orchestrator once for a running campaign", async () => {
    const server = fakeCampaignServer()
    server.mode.campaign = ASSIGNED
    const harness = await startCampaign(server)

    await harness.tick()

    expect(harness.createdSessions).toHaveLength(2)
    const [coordinator, orchestrator] = harness.createdSessions
    expect(coordinator!.input.agent).toBe("coordinator")
    expect(coordinator!.input.title).toContain("c-3")
    expect(coordinator!.input.title).toContain("coordinator")
    expect(orchestrator!.input.agent).toBeUndefined()
    expect(orchestrator!.input.title).toContain("c-3")
    expect(orchestrator!.input.title).toContain("orchestrator")
    expect(harness.userPrompts.map((one) => one.sessionID)).toEqual([coordinator!.id, orchestrator!.id])
    for (const one of harness.userPrompts) briefed(one.text)

    await harness.tick()

    expect(harness.createdSessions).toHaveLength(2)
    expect(harness.userPrompts).toHaveLength(2)
    const listed = harness.server.last().sessions
    expect(listed.map((one) => ({ session: one.session, role: one.role, counts: one.counts }))).toEqual(
      ROLES.map((role, index) => ({
        session: harness.createdSessions[index]!.id,
        role,
        counts: false,
      })),
    )
  })

  test.each([
    ["the coordinator", { coordinator: true, orchestrator: false }, "coordinator"],
    ["the orchestrator", { coordinator: false, orchestrator: true }, "orchestrator"],
  ])("creates only %s when only that role is assigned", async (_name, assignment, role) => {
    const server = fakeCampaignServer()
    server.mode.campaign = { ...CAMPAIGN, assignment }
    const harness = await startCampaign(server)

    await harness.tick()
    await harness.tick()

    expect(harness.createdSessions).toHaveLength(1)
    expect(harness.createdSessions[0]!.input.title).toContain(role)
    expect(harness.createdSessions[0]!.input.agent).toBe(role === "coordinator" ? "coordinator" : undefined)
    expect(harness.server.last().sessions.map((one) => one.role)).toEqual([role])
  })

  test("creates none without an assignment", async () => {
    const harness = await startCampaign()

    await harness.tick()

    expect(harness.createdSessions).toEqual([])
    expect(harness.userPrompts).toEqual([])
  })

  test("creates none for a stopped campaign until it runs", async () => {
    const server = fakeCampaignServer()
    server.mode.campaign = { ...ASSIGNED, status: "stopped" }
    const harness = await startCampaign(server)

    await harness.tick()
    expect(harness.createdSessions).toEqual([])

    server.mode.campaign = { ...ASSIGNED, status: "running" }
    await harness.tick()
    expect(harness.createdSessions).toHaveLength(2)
  })

  test("a restart creates and briefs them no more", async () => {
    const server = fakeCampaignServer()
    server.mode.campaign = ASSIGNED
    const storage = memoryStorage()
    const first = await startCampaign(server, { storage })
    await first.tick()
    expect(first.createdSessions).toHaveLength(2)
    await first.stop()

    const again = await startCampaign(server, { storage, project: first.project })
    await again.tick()

    expect(again.createdSessions).toEqual([])
    expect(again.userPrompts).toEqual([])
    expect(again.server.last().sessions.map((one) => one.role).sort()).toEqual([...ROLES].sort())
  })

  test("a new campaign gets its own sessions and brief", async () => {
    const server = fakeCampaignServer()
    server.mode.campaign = ASSIGNED
    const harness = await startCampaign(server)
    await harness.tick()

    server.mode.campaign = { ...ASSIGNED, id: "c-4", task_label: "campaign=c-4" }
    await harness.tick()
    await harness.tick()

    expect(harness.createdSessions).toHaveLength(4)
    expect(harness.createdSessions.slice(2).map((one) => one.input.title)).toEqual([
      expect.stringContaining("c-4"),
      expect.stringContaining("c-4"),
    ])
    expect(harness.userPrompts.slice(2).map((one) => one.text)).toEqual([
      expect.stringContaining("campaign=c-4"),
      expect.stringContaining("campaign=c-4"),
    ])
    expect(harness.server.last().sessions.map((one) => one.session)).toEqual(
      harness.createdSessions.slice(2).map((one) => one.id),
    )
  })

  test("a prompt that fails is tried on the next round without a new session", async () => {
    const server = fakeCampaignServer()
    server.mode.campaign = ASSIGNED
    const harness = await startCampaign(server)
    harness.failPrompt(1)

    await harness.tick()

    expect(harness.createdSessions).toHaveLength(2)
    expect(harness.userPrompts.map((one) => one.sessionID)).toEqual([harness.createdSessions[1]!.id])
    expect(harness.errors.some((error) => error.includes("coordinator session not briefed"))).toBe(true)

    await harness.tick()

    expect(harness.createdSessions).toHaveLength(2)
    expect(harness.userPrompts.map((one) => one.sessionID).sort()).toEqual(
      harness.createdSessions.map((one) => one.id).sort(),
    )
  })

  test("a failed creation is tried again and logged once", async () => {
    const server = fakeCampaignServer()
    server.mode.campaign = ASSIGNED
    const harness = await startCampaign(server)
    harness.failCreate(1)

    await harness.tick()
    expect(harness.createdSessions).toHaveLength(1)
    expect(harness.createdSessions[0]!.input.title).toContain("orchestrator")

    await harness.tick()
    expect(harness.createdSessions).toHaveLength(2)
    expect(harness.createdSessions.map((one) => one.input.title)).toEqual([
      expect.stringContaining("orchestrator"),
      expect.stringContaining("coordinator"),
    ])
    expect(harness.errors.filter((error) => error.includes("coordinator session not created"))).toHaveLength(1)
  })
})
