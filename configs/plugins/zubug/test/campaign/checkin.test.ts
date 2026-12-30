// Which machines and sessions take part, and what the check-in says.
import { afterEach, describe, expect, test } from "bun:test"
import { CHECK_IN_MS, nextDelay } from "../../src/campaign/limits.ts"
import { cleanupAll, memoryStorage, scratchDir } from "../harness.ts"
import { CAMPAIGN as CAMPAIGN_BASE, fakeCampaignServer, serve, startCampaign, TOKEN, workspace } from "./fake.ts"

const CAMPAIGN_WITH_ROLES = { ...CAMPAIGN_BASE, assignment: { coordinator: true, orchestrator: true } }

afterEach(cleanupAll)

const stateKey = (storage: ReturnType<typeof memoryStorage>): string =>
  [...storage.data.keys()].find((key) => key.startsWith("zubug.campaign.v1:")) ??
  (() => {
    throw new Error("campaign state not found")
  })()

// With a server the board is on too: its tools and its `execute.before`/`execute.after` hooks.
const BASE_REGISTRATIONS = [
  "context",
  "experimental.idle",
  "prompt",
  "tool",
  "tool",
  "tool.execute.after",
  "tool.execute.after",
  "tool.execute.before",
  "tool.execute.before",
]

describe("enrolment", () => {
  test("a machine that is not enrolled sends nothing and gates nothing", async () => {
    const harness = await startCampaign(fakeCampaignServer(), { settings: {} })

    await harness.before("ses_any", "subagent", { agent: "hunter" })
    await harness.before("ses_any", "opencode_session_create")
    await harness.stop()

    expect(harness.api()).toBeUndefined()
    expect(harness.server.requests.filter((request) => request.path.startsWith("/plugin/"))).toEqual([])
    expect(harness.disposed.sort()).toEqual(BASE_REGISTRATIONS)
  })

  test.each([
    ["the env setting", { settings: {}, env: { ZUBUG_CAMPAIGNS: "1" } }, true],
    ["plugin.json", { settings: { campaigns: true } }, true],
    ["an env setting that overrides plugin.json", { settings: { campaigns: true }, env: { ZUBUG_CAMPAIGNS: "0" } }, false],
  ])("enrolled by %s", async (_name, options, expected) => {
    const harness = await startCampaign(fakeCampaignServer(), options)

    expect(harness.api() !== undefined).toBe(expected)
  })

  test("an enrolled machine checks in only from the workspace location", async () => {
    const server = fakeCampaignServer()
    const elsewhere = scratchDir("elsewhere")

    const harness = await startCampaign(server, { project: elsewhere, env: { ZUBUG_SERVER_URL: `${serve(server)}/mcp`, ZUBUG_TOKEN: TOKEN, ZUBUG_CAMPAIGNS: "1" } })

    expect(harness.api()).toBeUndefined()
  })
})

describe("check-in", () => {
  test("says who the machine is and whether it is ready, with the bearer token and no Origin", async () => {
    const harness = await startCampaign()

    await harness.tick()
    await harness.tick()

    const [first, second] = harness.server.checkIns
    expect(first).toEqual({
      api: 1,
      machine: "hunt-box-1",
      boot_id: expect.stringMatching(/^b-[0-9a-f]+$/),
      zb_version: "9.9.9",
      ready: { workspace: true, model: true, context_watch: true },
      campaign: null,
      sessions: [],
      slots: [],
      findings: [],
      models: [
        { providerID: "fake", id: "m1" },
        { providerID: "fake", id: "m2" },
      ],
      current_model: { providerID: "fake", id: "m1" },
      model_error: null,
      warnings: [],
      applied: [],
    })
    expect(second).toMatchObject({ boot_id: first!.boot_id, campaign: "c-3" })
    expect(harness.server.requests[0]).toMatchObject({ authorization: `Bearer ${TOKEN}`, origin: null })
  })

  test("the loop checks in by itself and stops when the plugin stops", async () => {
    const harness = await startCampaign(fakeCampaignServer(), { seams: { manual: false, intervalMs: 10 } })
    const deadline = performance.now() + 2_000
    while (harness.server.checkIns.length < 2 && performance.now() < deadline) await Bun.sleep(5)

    expect(harness.server.checkIns.length).toBeGreaterThanOrEqual(2)
    await harness.stop()
    const count = harness.server.checkIns.length
    await Bun.sleep(60)
    expect(harness.server.checkIns.length).toBe(count)
  })

  test("without opencode-context-watch the machine is not ready for it", async () => {
    const harness = await startCampaign(fakeCampaignServer(), { plugins: [{ id: "other", state: { status: "active" } }] })

    await harness.tick()

    expect(harness.server.last().ready).toEqual({ workspace: true, model: true, context_watch: false })
  })

  test("lists campaign sessions only, and counts those under the foreman but not the review desk", async () => {
    const harness = await startCampaign()
    const foreman = await harness.foreman()
    harness.api()!.register("ses_coord", "coordinator")
    await harness.spawn(foreman, "ses_hunter", "hunter")
    await harness.spawn("ses_hunter", "ses_poc", "poc")
    await harness.spawn(foreman, "ses_desk", "review-desk")
    await harness.spawn("ses_coord", "ses_look", "explore")
    await harness.spawn("ses_coord", "ses_scout", "scout")
    harness.sessions.set("ses_mine", {})
    await harness.run("ses_mine")
    await harness.context("ses_mine")

    await harness.tick()

    const listed = harness.server.last().sessions.map(({ session, parent, role, counts }) => ({ session, parent, role, counts }))
    expect(listed).toEqual([
      { session: "ses_orc", parent: null, role: "orchestrator", counts: false },
      { session: "ses_coord", parent: null, role: "coordinator", counts: false },
      { session: "ses_hunter", parent: "ses_orc", role: "hunter", counts: true },
      { session: "ses_poc", parent: "ses_hunter", role: "poc", counts: true },
      { session: "ses_desk", parent: "ses_orc", role: "review-desk", counts: false },
      { session: "ses_look", parent: "ses_coord", role: "explore", counts: false },
      { session: "ses_scout", parent: "ses_coord", role: "scout", counts: true },
    ])
  })

  test("a descendant only the hooks have seen is found through its parents", async () => {
    const harness = await startCampaign()
    const foreman = await harness.foreman()
    harness.sessions.set("ses_hunter", { parentID: foreman, agent: "hunter" })
    harness.sessions.set("ses_poc", { parentID: "ses_hunter", agent: "poc" })

    await harness.context("ses_poc")
    await harness.tick()

    expect(harness.server.last().sessions.map((one) => one.session)).toEqual(["ses_orc", "ses_poc", "ses_hunter"])
  })

  test("tokens are the running totals in the server's names, and never go down", async () => {
    const harness = await startCampaign()
    const foreman = await harness.foreman()
    await harness.spawn(foreman, "ses_hunter")
    const hunter = harness.sessions.get("ses_hunter")!
    hunter.tokens = { input: 400, output: 40, reasoning: 10, cache: { read: 600, write: 5 } }

    await harness.tick()
    const first = harness.server.last().sessions.at(-1)!.tokens
    hunter.tokens = { input: 100, output: 90, reasoning: 0, cache: { read: 0, write: 0 } }
    await harness.tick()

    expect(first).toEqual({ input: 400, output: 40, reasoning: 10, cache_read: 600, cache_write: 5 })
    expect(harness.server.last().sessions.at(-1)!.tokens).toEqual({ input: 400, output: 90, reasoning: 10, cache_read: 600, cache_write: 5 })
  })

  test("an ended session and its findings are listed until a check-in succeeds, then no more", async () => {
    const harness = await startCampaign()
    const foreman = await harness.foreman()
    await harness.spawn(foreman, "ses_hunter")
    await harness.executeAfter({ sessionID: "ses_hunter", tool: "zb-1a_create_finding", status: "completed", input: { path: "example-platform/example-program/idor-export" } })
    await harness.end("ses_hunter")
    harness.server.mode.status = "down"
    await harness.tick()
    harness.server.mode.status = "up"

    await harness.tick()
    const delivered = harness.server.last()
    await harness.tick()

    expect(delivered.sessions.at(-1)).toMatchObject({ session: "ses_hunter", state: "ended" })
    expect(delivered.findings).toEqual(["example-platform/example-program/idor-export"])
    expect(harness.server.last().sessions).toEqual([])
    expect(harness.server.last().findings).toEqual([])
  })

  test("sends only new or changed sessions", async () => {
    const harness = await startCampaign()
    const foreman = await harness.foreman()
    await harness.spawn(foreman, "ses_hunter")
    await harness.tick()
    expect(harness.server.last().sessions.map((one) => one.session)).toEqual(["ses_orc", "ses_hunter"])

    await harness.tick()
    expect(harness.server.last().sessions).toEqual([])

    harness.sessions.get("ses_hunter")!.tokens = { input: 10, output: 2, reasoning: 0, cache: { read: 0, write: 0 } }
    await harness.tick()
    expect(harness.server.last().sessions.map((one) => one.session)).toEqual(["ses_hunter"])

    await harness.end("ses_hunter")
    await harness.tick()
    expect(harness.server.last().sessions).toEqual([
      expect.objectContaining({ session: "ses_hunter", state: "ended" }),
    ])
  })

  test("a failed check-in resends every session", async () => {
    const harness = await startCampaign()
    const foreman = await harness.foreman()
    await harness.spawn(foreman, "ses_hunter")
    await harness.tick()
    harness.server.mode.status = "down"
    await harness.tick()
    harness.server.mode.status = "up"

    await harness.tick()

    expect(harness.server.last().sessions.map((one) => one.session)).toEqual(["ses_orc", "ses_hunter"])
  })

  test("a campaign change resends every session when it returns", async () => {
    const harness = await startCampaign()
    const foreman = await harness.foreman()
    await harness.spawn(foreman, "ses_hunter")
    await harness.tick()
    harness.server.mode.campaign = { ...CAMPAIGN_BASE, id: "c-4", task_label: "campaign=c-4" }
    await harness.tick()
    harness.server.mode.campaign = CAMPAIGN_BASE
    await harness.tick()

    await harness.tick()

    expect(harness.server.last().sessions.map((one) => one.session)).toEqual(["ses_orc", "ses_hunter"])
  })

  test.each([
    ["no campaign", null],
    ["a different campaign", { ...CAMPAIGN_BASE, id: "c-4", task_label: "campaign=c-4" }],
  ])("a response naming %s does not mark an ended session reported", async (_name, answer) => {
    const harness = await startCampaign()
    const foreman = await harness.foreman()
    await harness.spawn(foreman, "ses_hunter")
    await harness.tick()
    await harness.end("ses_hunter")
    harness.server.mode.campaign = answer
    await harness.tick()
    expect(harness.server.last().sessions).toEqual([
      expect.objectContaining({ session: "ses_hunter", state: "ended" }),
    ])
    harness.server.mode.campaign = CAMPAIGN_BASE
    await harness.tick()

    await harness.tick()

    expect(harness.server.last().sessions.map((one) => one.session)).toEqual(["ses_orc", "ses_hunter"])
  })

  test("every 5 minutes every session is sent again", async () => {
    const harness = await startCampaign()
    const foreman = await harness.foreman()
    await harness.spawn(foreman, "ses_hunter")
    await harness.tick()
    await harness.tick()
    expect(harness.server.last().sessions).toEqual([])

    harness.clock.now += 5 * 60_000
    await harness.tick()

    expect(harness.server.last().sessions.map((one) => one.session)).toEqual(["ses_orc", "ses_hunter"])
  })

  test("an ended session that changes while its check-in is in flight is sent again", async () => {
    const harness = await startCampaign()
    const foreman = await harness.foreman()
    await harness.spawn(foreman, "ses_hunter")
    await harness.tick()
    await harness.end("ses_hunter")
    let release!: () => void
    harness.server.mode.checkInGate = new Promise<void>((resolve) => {
      release = resolve
    })
    const ticking = harness.tick()
    while (harness.server.checkIns.length < 3) await Bun.sleep(5)
    await harness.event("session.usage.updated", {
      sessionID: "ses_hunter",
      tokens: { input: 50, output: 5, reasoning: 0, cache: { read: 0, write: 0 } },
    })
    release()
    await ticking
    harness.server.mode.checkInGate = undefined

    await harness.tick()

    expect(harness.server.last().sessions).toEqual([
      expect.objectContaining({
        session: "ses_hunter",
        state: "ended",
        tokens: expect.objectContaining({ input: 50, output: 5 }),
      }),
    ])
  })

  const session = (overrides: Record<string, unknown> = {}) => ({
    role: "member",
    parent: "ses_orc",
    agent: "hunter",
    campaign: "c-3",
    counts: true,
    tokens: { input: 0, output: 0, reasoning: 0, cache_read: 0, cache_write: 0 },
    ...overrides,
  })
  const seed = async (sessions: Record<string, unknown>) => {
    const server = fakeCampaignServer()
    const storage = memoryStorage()
    const first = await startCampaign(server, { storage })
    await first.tick()
    await first.stop()
    const key = stateKey(storage)
    storage.data.set(key, { ...(storage.data.get(key) as object), sessions })
    const again = await startCampaign(server, { storage, project: first.project })
    return { server, again }
  }

  test("more than 4096 sessions are sent over check-ins with none lost", async () => {
    const sessions = Object.fromEntries(
      Array.from({ length: 4097 }, (_, index) => [`ses_${index}`, session()]),
    )
    const { server, again } = await seed(sessions)

    await again.tick()
    const firstBatch = server.last().sessions
    await again.tick()
    const secondBatch = server.last().sessions

    expect(firstBatch).toHaveLength(4096)
    expect(secondBatch).toHaveLength(1)
    const sent = [...firstBatch, ...secondBatch].map((one) => one.session)
    expect(new Set(sent).size).toBe(4097)
    expect(sent).toContain("ses_0")
    expect(sent).toContain("ses_4096")
  })

  test("roots and running sessions come first in a batch", async () => {
    const sessions = Object.fromEntries(
      Array.from({ length: 4097 }, (_, index) => [`ses_${index}`, session()]),
    )
    sessions["ses_coord"] = session({ role: "coordinator", parent: undefined, agent: undefined, counts: false })
    sessions["ses_orc"] = session({ role: "orchestrator", parent: undefined, agent: undefined, counts: false })
    const { server, again } = await seed(sessions)
    await again.run("ses_4096")

    await again.tick()

    const batch = server.last().sessions
    expect(batch).toHaveLength(4096)
    expect(batch.slice(0, 3).map((one) => one.session)).toEqual(["ses_coord", "ses_orc", "ses_4096"])
  })

  test("an ended session is reported only after a check-in carries it", async () => {
    const sessions = Object.fromEntries(
      Array.from({ length: 4096 }, (_, index) => [`ses_${index}`, session()]),
    )
    sessions["ses_ended"] = session({ ended: true })
    const { server, again } = await seed(sessions)

    await again.tick()
    expect(server.last().sessions.map((one) => one.session)).not.toContain("ses_ended")
    await again.tick()
    expect(server.last().sessions).toEqual([expect.objectContaining({ session: "ses_ended", state: "ended" })])
    await again.tick()
    expect(server.last().sessions).toEqual([])
  })

  test("a full resend in progress is not restarted by the 5 minute timer", async () => {
    const sessions = Object.fromEntries(
      Array.from({ length: 4097 }, (_, index) => [`ses_${index}`, session()]),
    )
    const { server, again } = await seed(sessions)

    await again.tick()
    expect(server.last().sessions).toHaveLength(4096)
    again.clock.now += 5 * 60_000
    await again.tick()

    expect(server.last().sessions).toHaveLength(1)
  })

  test("a change during a full resend is sent with the rest", async () => {
    const sessions = Object.fromEntries(
      Array.from({ length: 4097 }, (_, index) => [`ses_${index}`, session()]),
    )
    const { server, again } = await seed(sessions)

    await again.tick()
    expect(server.last().sessions).toHaveLength(4096)
    again.sessions.set("ses_0", { tokens: { input: 7, output: 0, reasoning: 0, cache: { read: 0, write: 0 } } })
    await again.tick()

    const second = server.last().sessions.map((one) => one.session)
    expect(second).toHaveLength(2)
    expect(second).toContain("ses_0")
    expect(second).toContain("ses_4096")
  })

  const findingCases: Array<{
    name: string
    session: string
    tool: string
    input: Record<string, unknown>
    expected: string[]
    result?: unknown
  }> = [
    { name: "a finding a campaign session created", session: "ses_hunter", tool: "zb-1a_create_finding", input: { path: "p/h/new-one" }, expected: ["p/h/new-one"] },
    { name: "a changed state, spelled as Code Mode does", session: "ses_hunter", tool: "zb-1a.update_finding", input: { ref: "p/h/moved", set: ["state=poc_verified"] }, expected: ["p/h/moved"] },
    {
      name: "a bare ref, from the finding's directory in the result",
      session: "ses_hunter",
      tool: "zb-1a_update_finding",
      input: { ref: "bare", set: ["state=poc_verified"] },
      expected: ["p/h/bare"],
      result: { output: "/store/findings/p/h/bare" },
    },
    { name: "a bare ref the result does not name", session: "ses_hunter", tool: "zb-1a_update_finding", input: { ref: "bare", set: ["state=poc_verified"] }, expected: ["bare"] },
    { name: "a change that leaves the state", session: "ses_hunter", tool: "zb-1a_update_finding", input: { ref: "p/h/same", set: ["title=x"] }, expected: [] },
    { name: "attached evidence", session: "ses_hunter", tool: "zb-1a_update_finding", input: { ref: "p/h/same", attach: ["a.txt"] }, expected: [] },
    { name: "a finding of an ordinary session", session: "ses_mine", tool: "zb-1a_create_finding", input: { path: "p/h/mine" }, expected: [] },
    { name: "another server's tool of the same name", session: "ses_hunter", tool: "other_create_finding", input: { path: "p/h/other" }, expected: [] },
  ]
  for (const c of findingCases)
    test(`reports ${c.name}`, async () => {
      const harness = await startCampaign()
      const foreman = await harness.foreman()
      await harness.spawn(foreman, "ses_hunter")

      await harness.executeAfter({
        sessionID: c.session,
        tool: c.tool,
        status: "completed",
        input: c.input,
        ...(c.result !== undefined ? { result: c.result } : {}),
      })
      await harness.tick()

      expect(harness.server.last().findings).toEqual(c.expected)
    })

  test("a server without campaigns is left in peace", async () => {
    const harness = await startCampaign()
    harness.server.mode.status = "missing"

    await harness.tick()
    await harness.tick()

    expect(harness.errors).toEqual([])
  })

  test("a finding ref over the server's 1 KiB entry limit is dropped, not sent", async () => {
    const harness = await startCampaign()
    const foreman = await harness.foreman()
    await harness.spawn(foreman, "ses_hunter")

    await harness.executeAfter({
      sessionID: "ses_hunter",
      tool: "zb-1a_create_finding",
      status: "completed",
      input: { path: `p/h/${"x".repeat(1024)}` },
    })
    await harness.tick()

    expect(harness.server.last().findings).toEqual([])
  })

  test("a persisted overlong finding entry is dropped instead of blocking every check-in", async () => {
    const server = fakeCampaignServer()
    const storage = memoryStorage()
    const first = await startCampaign(server, { storage })
    await first.tick()
    await first.stop()
    const key = stateKey(storage)
    storage.data.set(key, {
      ...(storage.data.get(key) as object),
      findings: [`p/h/${"x".repeat(1024)}`, "p/h/ok"],
    })

    const again = await startCampaign(server, { storage, project: first.project })
    await again.tick()

    expect(server.last().findings).toEqual(["p/h/ok"])
  })

  test("a persisted overlong applied entry is dropped instead of blocking every check-in", async () => {
    const server = fakeCampaignServer()
    const storage = memoryStorage()
    const first = await startCampaign(server, { storage })
    await first.tick()
    await first.stop()
    const overlong = `r-hunt-box-1-per_${"x".repeat(1024)}`
    const key = stateKey(storage)
    storage.data.set(key, {
      ...(storage.data.get(key) as object),
      applied: [overlong, "r-hunt-box-1-per_ok"],
    })

    const again = await startCampaign(server, { storage, project: first.project })
    await again.tick()

    expect(server.last().applied).toEqual(["r-hunt-box-1-per_ok"])
    expect((storage.data.get(key) as { applied: string[] }).applied).toEqual([])
  })

  test("a persisted overlong slot id is dropped and released before check-in", async () => {
    const server = fakeCampaignServer()
    const storage = memoryStorage()
    const first = await startCampaign(server, { storage })
    await first.tick()
    await first.stop()
    const at = Date.parse("2026-01-05T12:00:00Z")
    const overlong = `s-ses_a-call_${"x".repeat(1024)}`
    const key = stateKey(storage)
    storage.data.set(key, {
      ...(storage.data.get(key) as object),
      slots: {
        [overlong]: { session: "ses_a", campaign: "c-3", at, ends: 0 },
        "s-ses_a-call_ok": { session: "ses_a", campaign: "c-3", at, ends: 0 },
      },
    })

    const again = await startCampaign(server, { storage, project: first.project })
    await again.tick()

    expect(server.last().slots).toEqual(["s-ses_a-call_ok"])
    expect(server.slotDeletes).toEqual([overlong])
    expect(Object.keys((storage.data.get(key) as { slots: object }).slots)).toEqual(["s-ses_a-call_ok"])
  })

  test.each(["findings", "applied"] as const)(
    "a persisted %s list over 4096 is sent in bounded rounds",
    async (field) => {
      const server = fakeCampaignServer()
      const storage = memoryStorage()
      const first = await startCampaign(server, { storage })
      await first.tick()
      await first.stop()
      const values = Array.from({ length: 4097 }, (_, index) =>
        field === "findings" ? `p/h/f-${index}` : `r-hunt-box-1-per_${index}`,
      )
      const key = stateKey(storage)
      storage.data.set(key, { ...(storage.data.get(key) as object), [field]: values })

      const again = await startCampaign(server, { storage, project: first.project })
      await again.tick()
      expect(server.last()[field]).toHaveLength(4096)
      await again.tick()
      expect(server.last()[field]).toEqual([values[4096]])
      await again.tick()
      expect(server.last()[field]).toEqual([])
    },
  )

  test("persisted slots over 4096 are trimmed and released before check-in", async () => {
    const server = fakeCampaignServer()
    const storage = memoryStorage()
    const first = await startCampaign(server, { storage })
    await first.tick()
    await first.stop()
    const at = Date.parse("2026-01-05T12:00:00Z")
    const slots = Object.fromEntries(
      Array.from({ length: 4097 }, (_, index) => [
        `s-ses_a-call_${index}`,
        { session: "ses_a", campaign: "c-3", at, ends: 0 },
      ]),
    )
    const key = stateKey(storage)
    storage.data.set(key, { ...(storage.data.get(key) as object), slots })

    const again = await startCampaign(server, { storage, project: first.project })
    await again.tick()

    expect(server.last().slots).toHaveLength(4096)
    expect(server.slotDeletes).toEqual(["s-ses_a-call_4096"])
    expect(Object.keys((storage.data.get(key) as { slots: object }).slots)).toHaveLength(4096)
  })

  test("a new subagent slot is refused while 4096 slots are held", async () => {
    const server = fakeCampaignServer()
    server.mode.campaign = CAMPAIGN_WITH_ROLES
    const storage = memoryStorage()
    const first = await startCampaign(server, { storage })
    await first.tick()
    const foreman = first.createdSessions.find((one) => one.input.agent === "foreman")!.id
    await first.stop()
    const at = Date.parse("2026-01-05T12:00:00Z")
    const slots = Object.fromEntries(
      Array.from({ length: 4096 }, (_, index) => [
        `s-ses_other-call_${index}`,
        { session: "ses_other", campaign: "c-3", at, ends: 0 },
      ]),
    )
    const key = stateKey(storage)
    storage.data.set(key, { ...(storage.data.get(key) as object), slots })

    const again = await startCampaign(server, { storage, project: first.project })
    await again.tick()
    const puts = server.slotPuts.length

    await expect(again.before(foreman, "subagent", { agent: "hunter", description: "x", prompt: "hunt" }, "call_new")).rejects.toThrow("4096")
    expect(server.slotPuts).toHaveLength(puts)
  })

  test("a failing server is logged once, not on every round", async () => {
    const harness = await startCampaign()
    harness.server.mode.status = "down"

    await harness.tick()
    await harness.tick()

    expect(harness.errors.filter((error) => error.includes("check-in"))).toHaveLength(1)
    expect(harness.errors.join()).not.toContain(TOKEN)
  })

  test.each([
    [CHECK_IN_MS, false, false, 10_000],
    [40_000, false, false, 60_000],
    [60_000, false, false, 60_000],
    [20_000, false, true, 30_000],
    [60_000, false, true, 30_000],
    [60_000, true, true, CHECK_IN_MS],
  ])("after %p ms, ok %p, holding slots %p, the next check-in is in %p ms", (previous, ok, held, expected) => {
    expect(nextDelay(previous, ok, held)).toBe(expected)
  })

  test("a restart keeps the campaign sessions", async () => {
    const server = fakeCampaignServer()
    const storage = memoryStorage()
    const first = await startCampaign(server, { storage })
    const foreman = await first.foreman()
    await first.spawn(foreman, "ses_hunter")
    await first.tick()
    await first.stop()

    const again = await startCampaign(server, { storage, project: first.project })
    await again.tick()

    expect(server.last().sessions.map((one) => one.session)).toEqual(["ses_orc", "ses_hunter"])
  })

  test("a persisted session re-binds to the new campaign and its child does not inherit over", async () => {
    const server = fakeCampaignServer()
    const storage = memoryStorage()
    const first = await startCampaign(server, { storage })
    await first.tick()
    await first.stop()
    const key = stateKey(storage)
    storage.data.set(key, {
      ...(storage.data.get(key) as object),
      campaign: null,
      sessions: {
        ses_orc: {
          role: "orchestrator",
          campaign: "c-3",
          counts: false,
          tokens: { input: 0, output: 0, reasoning: 0, cache_read: 0, cache_write: 0 },
          over: true,
          latched: true,
        },
      },
    })
    server.mode.campaign = { ...CAMPAIGN_BASE, id: "c-4", task_label: "campaign=c-4" }
    const again = await startCampaign(server, { storage, project: first.project })
    await again.tick()
    await again.spawn("ses_orc", "ses_hunter", "hunter")
    await again.tick()

    const stored = (storage.data.get(key) as {
      sessions: Record<string, { campaign?: string; over?: boolean; latched?: boolean }>
    }).sessions
    expect(stored["ses_orc"]).toMatchObject({ campaign: "c-4", over: false, latched: false })
    expect(stored["ses_hunter"]).toMatchObject({ campaign: "c-4", parent: "ses_orc" })
    expect(stored["ses_hunter"]!.over).toBeFalsy()
  })

  test("a campaign change drops the roots of other campaigns", async () => {
    const server = fakeCampaignServer()
    const storage = memoryStorage()
    const first = await startCampaign(server, { storage })
    await first.tick()
    await first.stop()
    const key = stateKey(storage)
    storage.data.set(key, {
      ...(storage.data.get(key) as object),
      campaign: null,
      roots: { "c-3": { coordinator: { id: "ses_old", briefed: true } } },
    })
    server.mode.campaign = { ...CAMPAIGN_BASE, id: "c-4", task_label: "campaign=c-4" }
    const again = await startCampaign(server, { storage, project: first.project })
    await again.tick()

    expect((storage.data.get(key) as { roots: Record<string, unknown> }).roots).toEqual({})
  })

  test("a workspace with campaigns but no server does not start", async () => {
    const project = workspace("http://127.0.0.1:1")
    const harness = await startCampaign(fakeCampaignServer(), { project, env: { ZUBUG_SERVER_URL: "not a url" } })

    expect(harness.api()).toBeUndefined()
  })
})
