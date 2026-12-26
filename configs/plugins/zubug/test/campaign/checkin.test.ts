// Which machines and sessions take part, and what the check-in says.
import { afterEach, describe, expect, test } from "bun:test"
import { CHECK_IN_MS, nextDelay } from "../../src/campaign/limits.ts"
import { cleanupAll, memoryStorage, scratchDir } from "../harness.ts"
import { fakeCampaignServer, serve, startCampaign, TOKEN, workspace } from "./fake.ts"

afterEach(cleanupAll)

// With a server the board is on too: its tools and its `execute.after` hook.
const BASE_REGISTRATIONS = ["context", "experimental.idle", "prompt", "tool", "tool", "tool.execute.after", "tool.execute.before"]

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
      zb_version: "0.7.0",
      ready: { workspace: true, model: true, context_watch: true },
      campaign: null,
      sessions: [],
      slots: [],
      findings: [],
      quota_wait_until: null,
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

    expect(harness.server.last().sessions.map((one) => one.session)).toEqual(["ses_orc", "ses_hunter", "ses_poc"])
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
    expect(harness.server.last().sessions.map((one) => one.session)).toEqual(["ses_orc"])
    expect(harness.server.last().findings).toEqual([])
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

  test("a workspace with campaigns but no server does not start", async () => {
    const project = workspace("http://127.0.0.1:1")
    const harness = await startCampaign(fakeCampaignServer(), { project, env: { ZUBUG_SERVER_URL: "not a url" } })

    expect(harness.api()).toBeUndefined()
  })
})
