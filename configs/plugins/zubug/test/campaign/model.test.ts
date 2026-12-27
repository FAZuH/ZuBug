// The machine's model: what the plugin reports, and how it applies the web's
// chosen model to sessions in the workspace.
import { afterEach, describe, expect, test } from "bun:test"
import { cleanupAll, memoryStorage } from "../harness.ts"
import { CAMPAIGN, fakeCampaignServer, serve, startCampaign, workspace } from "./fake.ts"

afterEach(cleanupAll)

const MODEL_A = { providerID: "fake", id: "m1" }
const MODEL_B = { providerID: "fake", id: "m2" }

const quotaError = (message = "quota exhausted") => ({
  type: "provider.quota",
  message,
  status: 429,
  response: { body: "insufficient_quota" },
})

const modelGoneError = (message = "model unavailable") => ({
  type: "provider.invalid-request",
  message,
  status: 404,
  response: { body: "model_unavailable" },
})

describe("reporting", () => {
  test("check-in reports the enabled chat models and the default model", async () => {
    const harness = await startCampaign(fakeCampaignServer(), {
      models: [
        { id: "m1", providerID: "fake", name: "m1", enabled: true, type: "chat" },
        { id: "m1", providerID: "fake", name: "m1 again", enabled: true, type: "chat" },
        { id: "m2", providerID: "fake", name: "m2", enabled: false, type: "chat" },
        { id: "m3", providerID: "fake", name: "m3", enabled: true, type: "image" },
        { id: "m4", providerID: "fake", name: "m4", enabled: true },
        { id: "x".repeat(1025), providerID: "fake", name: "long", enabled: true, type: "chat" },
        { id: "m5", providerID: "p".repeat(1025), name: "long provider", enabled: true, type: "chat" },
      ],
    })

    await harness.tick()

    expect(harness.server.last().models).toEqual([
      { providerID: "fake", id: "m1" },
      { providerID: "fake", id: "m4" },
    ])
    expect(harness.server.last().current_model).toEqual(MODEL_A)
    expect(harness.server.last().model_error).toBeNull()
  })

  test("the model list is read at check-in, not at setup", async () => {
    const models = [{ id: "m1", providerID: "fake", name: "m1", enabled: true, type: "chat" }]
    const harness = await startCampaign(fakeCampaignServer(), { models })

    models.push({ id: "m2", providerID: "fake", name: "m2", enabled: true, type: "chat" })
    await harness.tick()

    expect(harness.server.last().models).toEqual([
      { providerID: "fake", id: "m1" },
      { providerID: "fake", id: "m2" },
    ])
  })
})

describe("applying the chosen model", () => {
  test("a web change switches every session in the workspace and new sessions", async () => {
    const sessions = new Map<string, { model?: { id: string; providerID: string } }>([
      ["ses_hand", { model: MODEL_A }],
      ["ses_other", { model: MODEL_A }],
    ])
    const harness = await startCampaign(fakeCampaignServer(), { sessions })
    harness.server.mode.model = MODEL_B

    await harness.tick()

    expect(harness.switchModelCalls).toEqual([
      { sessionID: "ses_hand", model: MODEL_B },
      { sessionID: "ses_other", model: MODEL_B },
    ])
    expect(sessions.get("ses_hand")?.model).toEqual(MODEL_B)
    await harness.tick()
    expect(harness.server.last().current_model).toEqual(MODEL_B)

    await harness.event("session.created", { sessionID: "ses_new" })

    expect(harness.switchModelCalls.at(-1)).toEqual({ sessionID: "ses_new", model: MODEL_B })
    expect(sessions.get("ses_new")?.model).toEqual(MODEL_B)
  })

  test("a campaign root is created with the chosen model", async () => {
    const harness = await startCampaign(fakeCampaignServer(), {
      settings: { campaigns: true },
    })
    harness.server.mode.model = MODEL_B
    harness.server.mode.campaign = { ...CAMPAIGN, assignment: { coordinator: false, orchestrator: true } }

    await harness.tick()

    expect(harness.createdSessions).toHaveLength(1)
    expect(harness.createdSessions[0]!.input.model).toEqual(MODEL_B)
    expect(harness.switchModelCalls).toEqual([])
  })

  test("a hand-picked model stays until the web setting changes", async () => {
    const sessions = new Map<string, { model?: { id: string; providerID: string } }>([
      ["ses_hand", { model: MODEL_A }],
    ])
    const harness = await startCampaign(fakeCampaignServer(), { sessions })
    harness.server.mode.model = MODEL_B
    await harness.tick()
    expect(harness.switchModelCalls).toHaveLength(1)

    // The user picks another model by hand.
    sessions.get("ses_hand")!.model = MODEL_A
    await harness.prompt("ses_hand")
    await harness.context("ses_hand")
    expect(harness.switchModelCalls).toHaveLength(1)

    // The web setting changes, so the plugin applies it again.
    harness.server.mode.model = MODEL_A
    await harness.tick()
    expect(harness.switchModelCalls.at(-1)).toEqual({ sessionID: "ses_hand", model: MODEL_A })
    expect(sessions.get("ses_hand")?.model).toEqual(MODEL_A)
  })

  test("a session that existed before the plugin started is switched on its first prompt", async () => {
    const sessions = new Map<string, { model?: { id: string; providerID: string } }>()
    const harness = await startCampaign(fakeCampaignServer(), { sessions })
    harness.server.mode.model = MODEL_B
    await harness.tick()

    sessions.set("ses_old", { model: MODEL_A })
    await harness.prompt("ses_old")

    expect(harness.switchModelCalls).toEqual([{ sessionID: "ses_old", model: MODEL_B }])
    expect(sessions.get("ses_old")?.model).toEqual(MODEL_B)
  })

  test("a restart keeps the chosen model and does not re-switch applied sessions", async () => {
    const storage = memoryStorage()
    const sessions = new Map<string, { model?: { id: string; providerID: string } }>([
      ["ses_hand", { model: MODEL_A }],
    ])
    const server = fakeCampaignServer()
    const project = workspace(serve(server))
    server.mode.model = MODEL_B
    const first = await startCampaign(server, { project, storage, sessions })
    await first.tick()
    expect(first.switchModelCalls).toHaveLength(1)
    await first.stop()

    const second = await startCampaign(server, { project, storage, sessions })
    await second.tick()
    expect(second.switchModelCalls).toEqual([])
    expect(second.server.last().current_model).toEqual(MODEL_B)

    await second.event("session.created", { sessionID: "ses_new" })
    expect(second.switchModelCalls).toEqual([{ sessionID: "ses_new", model: MODEL_B }])
  })

  test("an old server without a model field changes nothing", async () => {
    const sessions = new Map<string, { model?: { id: string; providerID: string } }>([
      ["ses_hand", { model: MODEL_A }],
    ])
    const harness = await startCampaign(fakeCampaignServer(), { sessions })

    await harness.tick()
    await harness.prompt("ses_hand")
    await harness.context("ses_hand")

    expect(harness.switchModelCalls).toEqual([])
    expect(harness.server.last().model_error).toBeNull()
    expect(harness.server.last().current_model).toEqual(MODEL_A)
  })

  test("a null model stops applying the chosen model", async () => {
    const sessions = new Map<string, { model?: { id: string; providerID: string } }>([
      ["ses_hand", { model: MODEL_A }],
    ])
    const harness = await startCampaign(fakeCampaignServer(), { sessions })
    harness.server.mode.model = MODEL_B
    await harness.tick()
    expect(harness.switchModelCalls).toHaveLength(1)

    harness.server.mode.model = null
    await harness.tick()
    await harness.event("session.created", { sessionID: "ses_new" })

    expect(harness.switchModelCalls).toHaveLength(1)
    expect(harness.server.last().current_model).toEqual(MODEL_B)
  })
})

describe("failures", () => {
  test("a quota failure is reported until the machine stop arrives, then dropped", async () => {
    const harness = await startCampaign(fakeCampaignServer())
    harness.server.mode.model = MODEL_B
    await harness.tick()

    await harness.event("session.step.failed", { sessionID: "ses_hand", error: quotaError() })
    await harness.tick()

    const first = harness.server.last().model_error
    expect(first).toMatchObject({ reason: "quota" })
    expect(first?.detail).toContain("quota exhausted")
    expect(typeof first?.id).toBe("string")
    expect(first?.id.length).toBeGreaterThan(0)

    harness.server.stop({
      scope: "machine",
      machine: "hunt-box-1",
      cause: "quota",
      mode: "force",
      interrupt: true,
      since: "2026-01-05T12:00:00Z",
    })
    await harness.tick()
    await harness.tick()
    expect(harness.server.last().model_error).toBeNull()

    harness.server.mode.stop = null
    await harness.event("session.step.failed", { sessionID: "ses_hand", error: quotaError("again") })
    await harness.tick()
    expect(harness.server.last().model_error?.id).not.toBe(first?.id)
  })

  test("a model-gone failure is reported as model, and a transient rate limit is ignored", async () => {
    const harness = await startCampaign(fakeCampaignServer())
    harness.server.mode.model = MODEL_B
    await harness.tick()

    await harness.event("session.step.failed", {
      sessionID: "ses_hand",
      error: { type: "provider.rate-limit", message: "slow down", status: 429 },
    })
    await harness.tick()
    expect(harness.server.last().model_error).toBeNull()

    await harness.event("session.execution.failed", { sessionID: "ses_hand", error: modelGoneError() })
    await harness.tick()
    expect(harness.server.last().model_error).toMatchObject({ reason: "model" })
    expect(harness.server.last().model_error?.detail).toContain("model unavailable")
  })

  test("a failed switch is reported, refuses campaign turns, and clears on a web change", async () => {
    const sessions = new Map<string, { model?: { id: string; providerID: string } }>([
      ["ses_hand", { model: MODEL_A }],
    ])
    const harness = await startCampaign(fakeCampaignServer(), { sessions })
    harness.server.mode.model = MODEL_B
    harness.failSwitchModel(1)

    await harness.tick()
    await harness.tick()

    expect(harness.server.last().model_error).toMatchObject({ reason: "model" })
    expect(harness.server.last().model_error?.detail).toContain("model switch rejected")
    expect(sessions.get("ses_hand")?.model).toEqual(MODEL_A)

    await harness.foreman("ses_orc")
    await expect(harness.context("ses_orc")).rejects.toThrow("model is unavailable")

    harness.server.mode.model = MODEL_A
    await harness.tick()
    await harness.tick()
    expect(harness.server.last().model_error).toBeNull()
    expect(harness.switchModelCalls).toContainEqual({ sessionID: "ses_hand", model: MODEL_A })
  })

  test("the error detail is redacted and capped at 16 KiB", async () => {
    const harness = await startCampaign(fakeCampaignServer())
    harness.server.mode.model = MODEL_B
    await harness.tick()

    const secret = "ghp_1234567890abcdef"
    await harness.event("session.step.failed", {
      sessionID: "ses_hand",
      error: quotaError(`${secret} ${"x".repeat(20 * 1024)}`),
    })
    await harness.tick()

    const detail = harness.server.last().model_error?.detail ?? ""
    expect(detail).not.toContain(secret)
    expect(Buffer.byteLength(detail, "utf8")).toBeLessThanOrEqual(16 * 1024)
  })
})
