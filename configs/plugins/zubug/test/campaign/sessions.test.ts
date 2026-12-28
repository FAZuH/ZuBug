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
    expect(orchestrator!.input.agent).toBe("foreman")
    expect(orchestrator!.input.title).toContain("c-3")
    expect(orchestrator!.input.title).toContain("foreman")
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

  test("the coordinator brief tells it to list existing tasks before creating any", async () => {
    const server = fakeCampaignServer()
    server.mode.campaign = ASSIGNED
    const harness = await startCampaign(server)

    await harness.tick()

    const coordinator = harness.createdSessions.find((one) => one.input.agent === "coordinator")!
    const brief = harness.userPrompts.find((one) => one.sessionID === coordinator.id)!.text
    expect(brief).toContain("existing tasks")
    expect(brief).toContain("do not create duplicates")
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
    expect(harness.createdSessions[0]!.input.title).toContain(role === "orchestrator" ? "foreman" : role)
    expect(harness.createdSessions[0]!.input.agent).toBe(role === "coordinator" ? "coordinator" : "foreman")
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
    expect(harness.createdSessions[0]!.input.title).toContain("foreman")

    await harness.tick()
    expect(harness.createdSessions).toHaveLength(2)
    expect(harness.createdSessions.map((one) => one.input.title)).toEqual([
      expect.stringContaining("foreman"),
      expect.stringContaining("coordinator"),
    ])
    expect(harness.errors.filter((error) => error.includes("coordinator session not created"))).toHaveLength(1)
  })

  test.each([
    ["coordinator", 0, "coordinator"],
    ["foreman", 1, "foreman"],
  ])("a deleted %s root session is created and briefed again", async (_name, index, agent) => {
    const server = fakeCampaignServer()
    server.mode.campaign = ASSIGNED
    const harness = await startCampaign(server)
    await harness.tick()
    const old = harness.createdSessions[index]!.id

    await harness.event("session.deleted", { sessionID: old })
    await harness.tick()
    await harness.tick()

    expect(harness.createdSessions).toHaveLength(3)
    const recreated = harness.createdSessions[2]!
    expect(recreated.input.agent).toBe(agent)
    expect(recreated.input.title).toContain("c-3")
    expect(harness.userPrompts.at(-1)?.sessionID).toBe(recreated.id)
    expect(harness.server.last().sessions.map((one) => one.session)).toContain(recreated.id)
  })

  test("a saved root whose session is gone is replaced once", async () => {
    const server = fakeCampaignServer()
    server.mode.campaign = ASSIGNED
    const storage = memoryStorage()
    const first = await startCampaign(server, { storage })
    await first.tick()
    const old = first.createdSessions.find((one) => one.input.agent === "coordinator")!.id
    await first.stop()

    const again = await startCampaign(server, {
      storage,
      project: first.project,
      sessionNotFound: new Set([old]),
      createdSessionPrefix: "replacement_",
    })
    await again.tick()
    await again.tick()

    expect(again.createdSessions).toHaveLength(1)
    const replacement = again.createdSessions[0]!
    expect(replacement.input.agent).toBe("coordinator")
    expect(replacement.id).not.toBe(old)
    expect(again.userPrompts).toEqual([expect.objectContaining({ sessionID: replacement.id })])
    expect(server.last().sessions.map((one) => one.session)).toContain(replacement.id)
    expect(server.last().sessions.map((one) => one.session)).not.toContain(old)
  })
})

describe("the foreman agent", () => {
  test("a workspace without the foreman agent gets no hunting session and is reported not ready", async () => {
    const server = fakeCampaignServer()
    server.mode.campaign = ASSIGNED
    const harness = await startCampaign(server)
    harness.readiness.foreman = false
    harness.readiness.coordinator = false

    await harness.tick()

    expect(harness.createdSessions).toEqual([])
    expect(harness.createdSessions.some((one) => one.input.agent !== "foreman" && one.input.agent !== "coordinator")).toBe(false)
    expect(harness.server.last().ready.workspace).toBe(false)
    expect(harness.errors.some((error) => error.includes("foreman agent is not available"))).toBe(true)
  })

  test("with only the foreman missing, the coordinator may still be created but no hunting session", async () => {
    const server = fakeCampaignServer()
    server.mode.campaign = ASSIGNED
    const harness = await startCampaign(server)
    harness.readiness.foreman = false

    await harness.tick()

    expect(harness.createdSessions.map((one) => one.input.agent)).toEqual(["coordinator"])
    expect(harness.server.last().ready.workspace).toBe(false)
  })

  test("a workspace without the coordinator agent is reported not ready and gets no coordinator", async () => {
    const server = fakeCampaignServer()
    server.mode.campaign = ASSIGNED
    const harness = await startCampaign(server)
    harness.readiness.coordinator = false

    await harness.tick()

    expect(harness.createdSessions.map((one) => one.input.agent)).not.toContain("coordinator")
    expect(harness.server.last().ready.workspace).toBe(false)
    expect(harness.errors.some((error) => error.includes("coordinator agent is not available"))).toBe(true)
  })

  test("a failed session.get refuses the hunting turn instead of failing open", async () => {
    const server = fakeCampaignServer()
    server.mode.campaign = ASSIGNED
    const harness = await startCampaign(server, { sessionGetFails: true })
    await harness.tick()
    const foreman = harness.createdSessions.find((one) => one.input.agent === "foreman")!.id

    await expect(harness.context(foreman)).rejects.toThrow("could not read the hunting session")
    await expect(harness.prompt(foreman)).rejects.toThrow("could not read the hunting session")
  })

  test("an unreadable agent field refuses the hunting turn instead of failing open", async () => {
    const server = fakeCampaignServer()
    server.mode.campaign = ASSIGNED
    const harness = await startCampaign(server)
    await harness.tick()
    const foreman = harness.createdSessions.find((one) => one.input.agent === "foreman")!.id
    harness.sessions.set(foreman, {})

    await expect(harness.context(foreman)).rejects.toThrow("agent could not be read")
    await expect(harness.prompt(foreman)).rejects.toThrow("agent could not be read")
  })

  test("a hunting session found on another agent is switched back before its next turn", async () => {
    const server = fakeCampaignServer()
    server.mode.campaign = ASSIGNED
    const harness = await startCampaign(server)
    await harness.tick()
    const foreman = harness.createdSessions.find((one) => one.input.agent === "foreman")!.id
    harness.sessions.set(foreman, { agent: "tester" })

    await harness.context(foreman)

    expect(harness.switchCalls).toEqual([{ sessionID: foreman, agent: "foreman" }])
    expect(harness.sessions.get(foreman)?.agent).toBe("foreman")
  })

  test("a user prompt switches the hunting session back before the turn starts", async () => {
    const server = fakeCampaignServer()
    server.mode.campaign = ASSIGNED
    const harness = await startCampaign(server)
    await harness.tick()
    const foreman = harness.createdSessions.find((one) => one.input.agent === "foreman")!.id
    harness.sessions.set(foreman, { agent: "tester" })

    await harness.prompt(foreman)

    expect(harness.switchCalls).toEqual([{ sessionID: foreman, agent: "foreman" }])
    expect(harness.sessions.get(foreman)?.agent).toBe("foreman")
  })

  test("a failed switch back refuses both a prompt and a context turn", async () => {
    const server = fakeCampaignServer()
    server.mode.campaign = ASSIGNED
    const harness = await startCampaign(server)
    await harness.tick()
    const foreman = harness.createdSessions.find((one) => one.input.agent === "foreman")!.id
    harness.sessions.set(foreman, { agent: "tester" })
    harness.failSwitchAgent(2)

    await expect(harness.prompt(foreman)).rejects.toThrow("not foreman")
    await expect(harness.context(foreman)).rejects.toThrow("not foreman")
  })

  test("a stop-lift notice switches the hunting session back before its synthetic message", async () => {
    const server = fakeCampaignServer()
    server.mode.campaign = ASSIGNED
    const harness = await startCampaign(server)
    await harness.tick()
    const foreman = harness.createdSessions.find((one) => one.input.agent === "foreman")!.id
    server.stop({ mode: "force", interrupt: true })
    await harness.tick()
    server.mode.stop = null
    harness.sessions.set(foreman, { agent: "tester" })

    await harness.tick()

    expect(harness.switchCalls).toEqual([{ sessionID: foreman, agent: "foreman" }])
    expect(harness.told(foreman)).toEqual([expect.objectContaining({ resume: true })])
  })

  test("a session opened by the user is never switched", async () => {
    const server = fakeCampaignServer()
    server.mode.campaign = ASSIGNED
    const harness = await startCampaign(server)
    await harness.tick()
    harness.sessions.set("ses_user", { agent: "tester" })

    await harness.context("ses_user")
    await harness.prompt("ses_user")

    expect(harness.switchCalls).toEqual([])
  })
})
