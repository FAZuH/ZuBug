// Permissions, questions and needs-you requests: what goes to the server, what
// is applied back, and what is never done (never "always", never auto-approved offline).
import { Buffer } from "node:buffer"
import { afterEach, describe, expect, test } from "bun:test"
import { cleanupAll, memoryStorage } from "../harness.ts"
import { CAMPAIGN, fakeCampaignServer, startCampaign } from "./fake.ts"

afterEach(cleanupAll)

const ASSIGNED = { ...CAMPAIGN, assignment: { coordinator: true, orchestrator: true } }

const PERMISSION = (fields: Record<string, unknown> = {}) => ({
  id: "per_1",
  sessionID: "ses_hunter",
  action: "shell",
  resources: ["curl", "https://app.example.com/export"],
  source: { type: "tool", messageID: "msg_1", id: "call_1" },
  metadata: {},
  ...fields,
})

const QUESTION_FORM = (fields: unknown[] = [
  {
    key: "q0",
    title: "Color",
    description: "Which color?",
    type: "select",
    custom: true,
    options: [
      { value: "red", label: "red", description: "Warm" },
      { value: "blue", label: "blue", description: "Cool" },
    ],
  },
  {
    key: "q1",
    title: "Sizes",
    description: "Which sizes?",
    type: "multiselect",
    custom: true,
    options: [
      { value: "small", label: "small", description: "S" },
      { value: "large", label: "large", description: "L" },
    ],
  },
]) => ({
  form: {
    id: "frm_1",
    sessionID: "ses_hunter",
    title: "Questions",
    metadata: { kind: "question", tool: { messageID: "msg_4", id: "call_4" } },
    fields,
  },
})

const askPermission = async (harness: Awaited<ReturnType<typeof startCampaign>>, fields: Record<string, unknown> = {}) => {
  const permission = PERMISSION(fields)
  const sessionID = String(permission.sessionID)
  harness.permissions.set(sessionID, [...(harness.permissions.get(sessionID) ?? []), permission])
  await harness.event("permission.asked", permission)
}

const askForm = async (harness: Awaited<ReturnType<typeof startCampaign>>, form = QUESTION_FORM()) => {
  const sessionID = String(form.form.sessionID)
  harness.forms.set(sessionID, [...(harness.forms.get(sessionID) ?? []), form.form])
  await harness.event("form.created", form)
}

async function hunting(server = fakeCampaignServer(), options: Parameters<typeof startCampaign>[1] = {}) {
  const harness = await startCampaign(server, options)
  const foreman = await harness.foreman()
  await harness.spawn(foreman, "ses_hunter")
  await harness.tick()
  return { harness, server, foreman, hunter: "ses_hunter" }
}

async function assigned(server = fakeCampaignServer(), options: Parameters<typeof startCampaign>[1] = {}) {
  server.mode.campaign = ASSIGNED
  const harness = await startCampaign(server, options)
  await harness.tick()
  const root = (agent: string) => harness.createdSessions.find((one) => one.input.agent === agent)!.id
  return { harness, server, coordinator: root("coordinator"), foreman: root("foreman") }
}

/** A string over a byte limit, even though its JS length can be under it. */
const over = (limit: number): string => "é".repeat(Math.floor(limit / 2) + 1)

const putAttempts = (server: ReturnType<typeof fakeCampaignServer>): number =>
  server.requests.filter((one) => one.method === "PUT" && one.path.startsWith("/plugin/requests/")).length

const deletes = (server: ReturnType<typeof fakeCampaignServer>): number =>
  server.requests.filter((one) => one.method === "DELETE" && one.path.startsWith("/plugin/requests/")).length

const waitFor = async (check: () => boolean, ms = 4000): Promise<void> => {
  const end = performance.now() + ms
  for (;;) {
    if (check()) return
    if (performance.now() > end) throw new Error("timed out waiting")
    await Bun.sleep(5)
  }
}

const storedPending = (
  harness: Awaited<ReturnType<typeof startCampaign>>,
  id: string,
): Record<string, unknown> | undefined => {
  for (const [key, value] of harness.storage.data) {
    if (!key.startsWith("zubug.campaign.v1:") || !value || typeof value !== "object") continue
    const pending = (value as { pending?: Record<string, Record<string, unknown>> }).pending
    if (pending?.[id]) return pending[id]
  }
  return undefined
}

describe("permissions", () => {
  test("a campaign session's shell ask is sent with the full command from execute.before", async () => {
    const { harness, server } = await hunting()
    await harness.before("ses_hunter", "shell", { command: "curl https://app.example.com/export && echo done" }, "call_1")

    await askPermission(harness)

    expect(server.requestPuts).toHaveLength(1)
    expect(server.requestPuts[0]).toMatchObject({
      id: "r-hunt-box-1-per_1",
      body: {
        campaign: "c-3",
        machine: "hunt-box-1",
        boot_id: expect.stringMatching(/^b-[0-9a-f]+$/),
        session: "ses_hunter",
        kind: "permission",
        tool: "shell",
        target: "curl https://app.example.com/export && echo done",
      },
    })
  })

  test("asks from sessions outside the campaign are left alone", async () => {
    const { harness, server } = await hunting()
    harness.sessions.set("ses_mine", {})
    await harness.run("ses_mine")

    await harness.event("permission.asked", PERMISSION({ id: "per_2", sessionID: "ses_mine" }))
    await harness.event("permission.asked", PERMISSION({ id: "per_3", sessionID: "ses_unknown" }))

    expect(server.requestPuts).toEqual([])
    expect(harness.permissionReplies).toEqual([])
  })

  test("edit sends file paths one per line and the patches as detail", async () => {
    const { harness, server } = await hunting()

    await askPermission(harness, {
      id: "per_edit",
      action: "edit",
      resources: ["src/app.txt"],
      metadata: {
        files: [
          { file: "src/app.txt", patch: "Index: src/app.txt\n-old\n+new" },
          { file: "src/b.txt", patch: "Index: src/b.txt\n-a\n+b" },
        ],
      },
      source: { type: "tool", id: "call_2" },
    })

    const body = server.requestPuts[0]!.body
    expect(body.tool).toBe("edit")
    expect(body.target).toBe("src/app.txt\nsrc/b.txt")
    expect(body.detail).toContain("Index: src/app.txt")
    expect(body.detail).toContain("Index: src/b.txt")
  })

  test("external_directory sends the path pattern and the command as detail", async () => {
    const { harness, server } = await hunting()
    await harness.before("ses_hunter", "shell", { command: "cat /srv/example/data.txt" }, "call_3")

    await askPermission(harness, {
      id: "per_ext",
      action: "external_directory",
      resources: ["/srv/example/*"],
      source: { type: "tool", id: "call_3" },
    })

    const body = server.requestPuts[0]!.body
    expect(body.tool).toBe("external_directory")
    expect(body.target).toBe("/srv/example/*")
    expect(body.detail).toBe("cat /srv/example/data.txt")
  })

  test("an unknown command gets a target of its own that no other grant can match", async () => {
    const { harness, server } = await hunting()

    await askPermission(harness, { id: "per_a", source: { type: "tool", id: "call_missing" } })
    await askPermission(harness, { id: "per_b", source: { type: "tool", id: "call_missing" } })

    const first = server.requestPuts[0]!.body.target as string
    const second = server.requestPuts[1]!.body.target as string
    expect(first).not.toBe(second)
    expect(first).toContain("per_a")
    expect(second).toContain("per_b")
  })

  test("an MCP tool ask puts its full arguments in detail and a target that follows the change", async () => {
    const { harness, server } = await hunting()
    const secret = "sk-mcp-abcdefgh12345678"
    const input = { name: "example-platform/example-program", title: "Example", note: `use ${secret}` }
    await askPermission(harness, {
      id: "per_mcp1",
      action: "zb-1a_add_program",
      resources: ["*"],
      metadata: { input },
      source: { type: "tool", messageID: "msg_1", id: "call_mcp1" },
    })
    await askPermission(harness, {
      id: "per_mcp2",
      action: "zb-1a_add_program",
      resources: ["*"],
      metadata: { input: { ...input, name: "example-platform/other" } },
      source: { type: "tool", messageID: "msg_2", id: "call_mcp2" },
    })

    const first = server.requestPuts[0]!.body
    const second = server.requestPuts[1]!.body
    expect(first.tool).toBe("zb-1a_add_program")
    expect(JSON.parse(String(first.detail))).toEqual(input)
    // Raw goes to the server, which masks it before the page sees it.
    expect(first.detail).toContain(secret)
    expect(JSON.parse(String(first.target))).toEqual(input)
    expect(first.target).not.toBe("*")
    expect(second.target).not.toBe(first.target)
  })

  test("a Code Mode nested tool ask carries its arguments and a change-bound target", async () => {
    const { harness, server } = await hunting()
    const input = { name: "example-platform/example-program", set: ["title=Changed"] }
    await askPermission(harness, {
      id: "per_nested",
      action: "zb-1a_update_program",
      resources: ["*"],
      metadata: { input },
      source: { type: "tool", messageID: "msg_7", id: "call_msg_7_1" },
    })

    const body = server.requestPuts[0]!.body
    expect(body.tool).toBe("zb-1a_update_program")
    expect(JSON.parse(String(body.detail))).toEqual(input)
    expect(JSON.parse(String(body.target))).toEqual(input)
  })

  test("a plugin tool ask without metadata arguments takes them from execute.before", async () => {
    const { harness, server } = await hunting()
    const input = { detail: "Needs a second account", task: "41" }
    await harness.before("ses_hunter", "zubug_needs_you", input, "call_ny")

    await askPermission(harness, {
      id: "per_ny",
      action: "zubug_needs_you",
      resources: ["*"],
      metadata: {},
      source: { type: "tool", messageID: "msg_3", id: "call_ny" },
    })

    const body = server.requestPuts[0]!.body
    expect(body.tool).toBe("zubug_needs_you")
    expect(JSON.parse(String(body.detail))).toEqual(input)
    expect(JSON.parse(String(body.target))).toEqual(input)
  })

  test("the raw target and detail go to the server, which hashes raw before masking", async () => {
    const { harness, server } = await hunting()
    const secret = "sk-abcdefgh12345678"
    await harness.before("ses_hunter", "shell", { command: `curl -H 'Authorization: ${secret}' https://app.example.com` }, "call_1")

    await askPermission(harness, { message: `using ${secret}` })

    const body = server.requestPuts[0]!.body
    expect(body.target).toBe(`curl -H 'Authorization: ${secret}' https://app.example.com`)
    expect(body.detail).toBe(`using ${secret}`)
  })

  test("auto accept replies once and sends no request; it never sends always", async () => {
    const server = fakeCampaignServer()
    server.mode.autoAccept = true
    const { harness } = await hunting(server)

    await askPermission(harness)

    expect(harness.permissionReplies).toEqual([
      { sessionID: "ses_hunter", requestID: "per_1", decision: "once" },
    ])
    expect(harness.permissionReplies.some((one) => one.decision === "always")).toBe(false)
    expect(server.requestPuts).toEqual([])
  })

  test("a repeated permission.asked for the same id auto-accepts only once", async () => {
    const server = fakeCampaignServer()
    server.mode.autoAccept = true
    const { harness } = await hunting(server)

    await askPermission(harness)
    await harness.event("permission.asked", PERMISSION())

    expect(harness.permissionReplies).toEqual([
      { sessionID: "ses_hunter", requestID: "per_1", decision: "once" },
    ])
    expect(server.requestPuts).toEqual([])
  })

  test("with the server unreachable auto accept is off and nothing is approved", async () => {
    const server = fakeCampaignServer()
    server.mode.autoAccept = true
    const { harness } = await hunting(server)
    server.mode.status = "down"
    await harness.tick()

    await askPermission(harness)

    expect(harness.permissionReplies).toEqual([])
    expect(server.requestPuts).toEqual([])
    server.mode.status = "up"
    await harness.tick()
    expect(server.requestPuts).toHaveLength(1)
    expect(harness.permissionReplies).toEqual([])

    server.mode.decisions = [{ id: "r-hunt-box-1-per_1", outcome: "approved_once" }]
    await harness.tick()
    expect(harness.permissionReplies).toEqual([
      { sessionID: "ses_hunter", requestID: "per_1", decision: "once" },
    ])
  })

  test("a restored process treats auto accept as off until a check-in succeeds", async () => {
    const server = fakeCampaignServer()
    server.mode.autoAccept = true
    const storage = memoryStorage()
    const first = await hunting(server, { storage })
    await first.harness.stop()
    const again = await startCampaign(server, { storage, project: first.harness.project })

    await askPermission(again, { id: "per_9" })

    expect(again.permissionReplies).toEqual([])
    expect(server.requestPuts).toEqual([])
    await again.tick()
    expect(server.requestPuts).toHaveLength(1)
    expect(again.permissionReplies).toEqual([])
    server.mode.decisions = [{ id: "r-hunt-box-1-per_9", outcome: "approved_once" }]
    await again.tick()
    expect(again.permissionReplies).toEqual([
      { sessionID: "ses_hunter", requestID: "per_9", decision: "once" },
    ])
  })

  test("approvals are applied before refusals when one check-in brings both", async () => {
    const { harness, server } = await hunting()
    await askPermission(harness, { id: "per_ok" })
    await askPermission(harness, { id: "per_no" })
    server.mode.decisions = [
      { id: "r-hunt-box-1-per_no", outcome: "refused_with_other" },
      { id: "r-hunt-box-1-per_ok", outcome: "approved_campaign" },
    ]

    await harness.tick()

    expect(harness.permissionReplies).toEqual([
      { sessionID: "ses_hunter", requestID: "per_ok", decision: "once" },
      {
        sessionID: "ses_hunter",
        requestID: "per_no",
        decision: "reject",
        message: "Another permission request in this session was refused.",
      },
    ])
    expect(harness.permissionReplies.some((one) => one.decision === "always")).toBe(false)
  })

  test("a refusal keeps the admin's message; an expiry refuses with a message too", async () => {
    const { harness, server } = await hunting()
    await askPermission(harness, { id: "per_1" })
    await askPermission(harness, { id: "per_2" })
    server.mode.decisions = [
      { id: "r-hunt-box-1-per_1", outcome: "refused", message: "Use the test account." },
      { id: "r-hunt-box-1-per_2", outcome: "expired" },
    ]

    await harness.tick()

    const replies = harness.permissionReplies
    expect(replies[0]).toMatchObject({ requestID: "per_1", decision: "reject", message: "Use the test account." })
    expect(replies[1]).toMatchObject({ requestID: "per_2", decision: "reject" })
    expect(String(replies[1]!.message).trim()).not.toBe("")
  })

  test("applied ids are listed until a check-in succeeds, then dropped", async () => {
    const { harness, server } = await hunting()
    await askPermission(harness)
    server.mode.decisions = [{ id: "r-hunt-box-1-per_1", outcome: "approved_once" }]
    await harness.tick()

    await harness.tick()
    expect(server.last().applied).toEqual(["r-hunt-box-1-per_1"])
    await harness.tick()
    expect(server.last().applied).toEqual([])
  })

  test("a failed reply keeps the decision unapplied until it works again", async () => {
    const { harness, server } = await hunting()
    await askPermission(harness)
    server.mode.decisions = [{ id: "r-hunt-box-1-per_1", outcome: "approved_once" }]
    harness.failPermissionReply(1)

    await harness.tick()
    expect(harness.permissionReplies).toEqual([])

    await harness.tick()
    expect(harness.permissionReplies).toHaveLength(1)
    expect(harness.permissionReplies[0]).toMatchObject({ requestID: "per_1", decision: "once" })
  })

  test("a not-found permission reply is treated as done, quiet and not retried", async () => {
    const { harness, server } = await hunting()
    await askPermission(harness)
    server.mode.decisions = [{ id: "r-hunt-box-1-per_1", outcome: "approved_once" }]
    harness.failPermissionReplyNotFound(1)

    await harness.tick()

    expect(harness.permissionReplies).toEqual([])
    expect(harness.errors.filter((error) => error.includes("campaign permission reply"))).toEqual([])
    expect(storedPending(harness, "r-hunt-box-1-per_1")).toBeUndefined()

    await harness.tick()
    expect(server.last().applied).toEqual(["r-hunt-box-1-per_1"])
    expect(harness.permissionReplies).toEqual([])
    expect(harness.errors.filter((error) => error.includes("campaign permission reply"))).toEqual([])
  })

  test("concurrent replies to the same permission send one reply", async () => {
    let release!: () => void
    const gate = new Promise<void>((resolve) => {
      release = resolve
    })
    let entered = 0
    let enteredTwo: (() => void) | undefined
    const two = new Promise<void>((resolve) => {
      enteredTwo = resolve
    })
    const server = fakeCampaignServer()
    server.mode.autoAccept = true
    const { harness } = await hunting(server, {
      onPermissionReply: async () => {
        entered += 1
        if (entered === 2) enteredTwo?.()
        await gate
      },
    })
    harness.permissions.set("ses_hunter", [PERMISSION()])
    harness.emitData("permission.asked", PERMISSION())
    await waitFor(() => entered >= 1)
    server.mode.decisions = [{ id: "r-hunt-box-1-per_1", outcome: "approved_once" }]

    const ticking = harness.tick()
    await Promise.race([two, Bun.sleep(100)])
    release()
    await ticking
    await waitFor(() => harness.permissionReplies.length >= 1)
    await Bun.sleep(20)

    expect(harness.permissionReplies).toHaveLength(1)
    expect(harness.permissionReplies[0]).toMatchObject({ requestID: "per_1", decision: "once" })
  })

  test("a permission answered in OpenCode is withdrawn from the server", async () => {
    const { harness, server } = await hunting()
    await askPermission(harness)

    await harness.event("permission.replied", { sessionID: "ses_hunter", requestID: "per_1" })

    expect(server.requestDeletes).toEqual(["r-hunt-box-1-per_1"])
  })

  test("a form answered in OpenCode without an event is withdrawn from the server", async () => {
    const { harness, server } = await hunting()
    await askForm(harness)
    harness.forms.set("ses_hunter", [])

    await harness.tick()

    expect(server.requestDeletes).toEqual(["r-hunt-box-1-frm_1"])
  })

  test("a deleted session withdraws its pending permission", async () => {
    const { harness, server } = await hunting()
    await askPermission(harness)

    await harness.event("session.deleted", { sessionID: "ses_hunter" })

    expect(server.requestDeletes).toEqual(["r-hunt-box-1-per_1"])
  })

  test("a permission found gone from OpenCode on a check-in is withdrawn too", async () => {
    const { harness, server } = await hunting()
    await askPermission(harness)
    harness.permissions.set("ses_hunter", [])

    await harness.tick()

    expect(server.requestDeletes).toEqual(["r-hunt-box-1-per_1"])
  })

  test("permissions OpenCode already holds when the plugin starts are listed and sent", async () => {
    const server = fakeCampaignServer()
    const storage = memoryStorage()
    const first = await hunting(server, { storage })
    // Restore with a workspace pointing at the same server, and one pending permission.
    const again = await startCampaign(server, {
      storage,
      project: first.harness.project,
      permissions: { ses_hunter: [{ ...PERMISSION(), id: "per_old" }] },
    })
    await again.tick()

    expect(server.requestPuts.some((put) => put.id === "r-hunt-box-1-per_old")).toBe(true)
  })

  test("the plugin's own timer refuses a permission and cancels a question without the server", async () => {
    const { harness, server } = await hunting()
    await askPermission(harness, { id: "per_1" })
    await askForm(harness)
    server.mode.status = "down"
    harness.clock.now += 31 * 60_000

    await harness.tick()

    expect(harness.permissionReplies).toHaveLength(1)
    expect(harness.permissionReplies[0]).toMatchObject({ requestID: "per_1", decision: "reject" })
    expect(String(harness.permissionReplies[0]!.message)).toContain("timed out")
    expect(harness.formCancels).toHaveLength(1)
    expect(harness.formCancels[0]).toMatchObject({ formID: "frm_1" })
    expect(String(harness.formCancels[0]!.message)).toContain("timed out")
    expect(server.requestDeletes).toEqual([])
  })
})

describe("campaign roots and scouts", () => {
  test("a coordinator root's .env ask goes to the server with its session", async () => {
    const { harness, server, coordinator } = await assigned()

    await askPermission(harness, { id: "per_env", sessionID: coordinator, action: "read", resources: ["app.env"] })

    expect(server.requestPuts).toEqual([
      expect.objectContaining({
        id: "r-hunt-box-1-per_env",
        body: expect.objectContaining({
          campaign: "c-3",
          machine: "hunt-box-1",
          session: coordinator,
          kind: "permission",
          tool: "read",
        }),
      }),
    ])
  })

  test("a foreman root's permission ask is forwarded and a server decision replies in the root", async () => {
    const { harness, server, foreman } = await assigned()
    await askPermission(harness, { id: "per_root", sessionID: foreman })
    server.mode.decisions = [{ id: "r-hunt-box-1-per_root", outcome: "approved_once" }]

    await harness.tick()

    expect(harness.permissionReplies).toEqual([
      { sessionID: foreman, requestID: "per_root", decision: "once" },
    ])
  })

  test("a coordinator->scout child's permission ask and needs-you request go to the server", async () => {
    const server = fakeCampaignServer()
    server.mode.campaign = { ...CAMPAIGN, assignment: { coordinator: true, orchestrator: false } }
    const harness = await startCampaign(server)
    await harness.tick()
    const coordinator = harness.createdSessions[0]!.id
    await harness.spawn(coordinator, "ses_scout", "scout")

    await askPermission(harness, { id: "per_scout", sessionID: "ses_scout", action: "read", resources: ["app.env"] })
    const card = await harness.callTool("zubug_needs_you", "ses_scout", { detail: "Needs a second account." })

    expect(card.content).toContain("filed")
    expect(server.requestPuts.map((one) => ({ id: one.id, session: one.body.session, kind: one.body.kind }))).toEqual([
      { id: "r-hunt-box-1-per_scout", session: "ses_scout", kind: "permission" },
      { id: expect.stringMatching(/^r-hunt-box-1-ny_[0-9a-f]+$/), session: "ses_scout", kind: "needs_you" },
    ])
  })

  test("a saved missing coordinator root withdraws its pending request and its replacement holds the next", async () => {
    const server = fakeCampaignServer()
    const storage = memoryStorage()
    const first = await assigned(server, { storage })
    await askPermission(first.harness, {
      id: "per_missing",
      sessionID: first.coordinator,
      action: "read",
      resources: ["app.env"],
    })
    await first.harness.stop()

    const again = await startCampaign(server, {
      storage,
      project: first.harness.project,
      sessionNotFound: new Set([first.coordinator]),
      createdSessionPrefix: "replacement_",
    })
    await again.tick()

    expect(server.requestDeletes).toEqual(["r-hunt-box-1-per_missing"])
    expect(again.createdSessions).toHaveLength(1)
    const replacement = again.createdSessions[0]!.id
    expect(replacement).not.toBe(first.coordinator)

    await askPermission(again, { id: "per_new", sessionID: replacement, action: "read", resources: ["app.env"] })
    expect(server.requestPuts.map((one) => ({ id: one.id, session: one.body.session })).at(-1)).toEqual({
      id: "r-hunt-box-1-per_new",
      session: replacement,
    })
  })

  test("a missing saved root withdraws its pending permission and question before prompting the replacement", async () => {
    const server = fakeCampaignServer()
    const storage = memoryStorage()
    const first = await assigned(server, { storage })
    await askPermission(first.harness, {
      id: "per_missing",
      sessionID: first.coordinator,
      action: "read",
      resources: ["app.env"],
    })
    const form = QUESTION_FORM()
    form.form.sessionID = first.coordinator
    await askForm(first.harness, form)
    await first.harness.stop()

    const deletesAtPrompt: string[][] = []
    const again = await startCampaign(server, {
      storage,
      project: first.harness.project,
      sessionNotFound: new Set([first.coordinator]),
      createdSessionPrefix: "replacement_",
      permissions: { [first.coordinator]: first.harness.permissions.get(first.coordinator)! },
      forms: { [first.coordinator]: first.harness.forms.get(first.coordinator)! },
      onPrompt: () => {
        deletesAtPrompt.push([...server.requestDeletes])
      },
    })
    await again.tick()

    expect(again.userPrompts).toHaveLength(1)
    expect(deletesAtPrompt).toEqual([["r-hunt-box-1-per_missing", "r-hunt-box-1-frm_1"]])
    expect(server.requestDeletes).toEqual(["r-hunt-box-1-per_missing", "r-hunt-box-1-frm_1"])
  })

  test.each(["coordinator", "foreman"] as const)(
    "a tick in flight while a deleted %s root withdraws requests prompts the replacement after the DELETE",
    async (role) => {
      const server = fakeCampaignServer()
      let promptSeen = (): void => {}
      const prompted = new Promise<void>((resolve) => {
        promptSeen = resolve
      })
      let released = false
      let watching = false
      let promptedBeforeRelease = false
      const deletesAtPrompt: string[][] = []
      const { harness, coordinator, foreman } = await assigned(server, {
        onPrompt: () => {
          if (!watching) return
          if (!released) promptedBeforeRelease = true
          deletesAtPrompt.push([...server.requestDeletes])
          promptSeen()
        },
      })
      const deleted = role === "coordinator" ? coordinator : foreman
      const active = role === "coordinator" ? foreman : coordinator
      await askPermission(harness, {
        id: "per_deleted",
        sessionID: deleted,
        action: "read",
        resources: ["app.env"],
      })
      const form = QUESTION_FORM()
      form.form.sessionID = deleted
      await askForm(harness, form)
      await askPermission(harness, {
        id: "per_active",
        sessionID: active,
        action: "read",
        resources: ["app.env"],
      })

      let releaseCheckIn!: () => void
      server.mode.checkInGate = new Promise<void>((resolve) => {
        releaseCheckIn = resolve
      })
      let releaseDelete!: () => void
      server.mode.requestDeleteGate = new Promise<void>((resolve) => {
        releaseDelete = resolve
      })
      watching = true

      const ticking = harness.tick()
      await waitFor(() => server.checkIns.length >= 2)
      const deleting = harness.event("session.deleted", { sessionID: deleted })
      await waitFor(() =>
        server.requests.some(
          (one) => one.method === "DELETE" && one.path === "/plugin/requests/r-hunt-box-1-per_deleted",
        ),
      )
      releaseCheckIn()
      await Promise.race([prompted, Bun.sleep(200)])

      released = true
      releaseDelete()
      await deleting
      await ticking

      expect(promptedBeforeRelease).toBe(false)
      expect(deletesAtPrompt).toEqual([["r-hunt-box-1-per_deleted", "r-hunt-box-1-frm_1"]])
      expect(server.requestDeletes).toEqual(["r-hunt-box-1-per_deleted", "r-hunt-box-1-frm_1"])
      expect(server.openIds()).toEqual(["r-hunt-box-1-per_active"])
    },
  )

  test("a restart with closing pending requests withdraws both roots' requests before prompting replacements", async () => {
    const server = fakeCampaignServer()
    const storage = memoryStorage()
    const first = await assigned(server, { storage })
    await askPermission(first.harness, {
      id: "per_coord_old",
      sessionID: first.coordinator,
      action: "read",
      resources: ["app.env"],
    })
    const form = QUESTION_FORM()
    form.form.id = "frm_fore_old"
    form.form.sessionID = first.foreman
    await askForm(first.harness, form)
    await first.harness.stop()
    const key = [...storage.data.keys()].find((one) => one.startsWith("zubug.campaign.v1:"))!
    const stored = storage.data.get(key) as {
      roots?: Record<string, unknown>
      sessions?: Record<string, unknown>
      pending?: Record<string, Record<string, unknown>>
    }
    storage.data.set(key, {
      ...stored,
      roots: {},
      sessions: {},
      pending: {
        ...stored.pending,
        "r-hunt-box-1-per_coord_old": { ...stored.pending!["r-hunt-box-1-per_coord_old"], closing: true },
        "r-hunt-box-1-frm_fore_old": { ...stored.pending!["r-hunt-box-1-frm_fore_old"], closing: true },
      },
    })

    const deletesAtPrompt: string[][] = []
    const again = await startCampaign(server, {
      storage,
      project: first.harness.project,
      createdSessionPrefix: "replacement_",
      onPrompt: () => {
        deletesAtPrompt.push([...server.requestDeletes])
      },
    })
    await again.tick()

    expect(again.createdSessions).toHaveLength(2)
    expect(again.userPrompts).toHaveLength(2)
    expect(deletesAtPrompt).toEqual([
      ["r-hunt-box-1-per_coord_old", "r-hunt-box-1-frm_fore_old"],
      ["r-hunt-box-1-per_coord_old", "r-hunt-box-1-frm_fore_old"],
    ])
    expect(server.requestDeletes).toEqual(["r-hunt-box-1-per_coord_old", "r-hunt-box-1-frm_fore_old"])
    expect(server.openIds()).toEqual([])
  })

  test("a failed DELETE leaves the request closing to retry while the replacements are still prompted", async () => {
    const server = fakeCampaignServer()
    const storage = memoryStorage()
    const first = await assigned(server, { storage })
    await askPermission(first.harness, {
      id: "per_old",
      sessionID: first.coordinator,
      action: "read",
      resources: ["app.env"],
    })
    const form = QUESTION_FORM()
    form.form.id = "frm_old"
    form.form.sessionID = first.foreman
    await askForm(first.harness, form)
    await first.harness.stop()
    const key = [...storage.data.keys()].find((one) => one.startsWith("zubug.campaign.v1:"))!
    const stored = storage.data.get(key) as {
      roots?: Record<string, unknown>
      sessions?: Record<string, unknown>
      pending?: Record<string, Record<string, unknown>>
    }
    storage.data.set(key, {
      ...stored,
      roots: {},
      sessions: {},
      pending: {
        ...stored.pending,
        "r-hunt-box-1-per_old": { ...stored.pending!["r-hunt-box-1-per_old"], closing: true },
        "r-hunt-box-1-frm_old": { ...stored.pending!["r-hunt-box-1-frm_old"], closing: true },
      },
    })
    server.mode.requestDeleteFail = 500

    const attemptsAtPrompt: number[] = []
    const again = await startCampaign(server, {
      storage,
      project: first.harness.project,
      createdSessionPrefix: "replacement_",
      onPrompt: () => {
        attemptsAtPrompt.push(deletes(server))
      },
    })
    await again.tick()

    expect(attemptsAtPrompt).toEqual([2, 2])
    expect(again.userPrompts).toHaveLength(2)
    expect(storedPending(again, "r-hunt-box-1-per_old")?.closing).toBe(true)
    expect(storedPending(again, "r-hunt-box-1-frm_old")?.closing).toBe(true)
    expect(server.requestDeletes).toEqual([])
    expect(server.openIds()).toEqual(["r-hunt-box-1-per_old", "r-hunt-box-1-frm_old"])

    server.mode.requestDeleteFail = null
    await again.tick()

    expect(server.requestDeletes).toEqual(["r-hunt-box-1-per_old", "r-hunt-box-1-frm_old"])
    expect(storedPending(again, "r-hunt-box-1-per_old")).toBeUndefined()
    expect(storedPending(again, "r-hunt-box-1-frm_old")).toBeUndefined()
    expect(server.openIds()).toEqual([])
  })
})

describe("stale campaign state", () => {
  test("a persisted session re-bound to the new campaign forwards its permission ask", async () => {
    const server = fakeCampaignServer()
    const storage = memoryStorage()
    const first = await startCampaign(server, { storage })
    await first.tick()
    await first.stop()
    const key = [...storage.data.keys()].find((one) => one.startsWith("zubug.campaign.v1:"))!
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
    server.mode.campaign = { ...CAMPAIGN, id: "c-4", task_label: "campaign=c-4" }
    const again = await startCampaign(server, { storage, project: first.project })
    await again.tick()

    await askPermission(again, { id: "per_rebound", sessionID: "ses_orc", action: "read", resources: ["app.env"] })
    await again.tick()

    expect(again.permissionReplies).toEqual([])
    expect(server.requestPuts).toEqual([
      expect.objectContaining({
        id: "r-hunt-box-1-per_rebound",
        body: expect.objectContaining({ campaign: "c-4", session: "ses_orc", kind: "permission" }),
      }),
    ])
    expect(server.requestDeletes).toEqual([])
    expect(storedPending(again, "r-hunt-box-1-per_rebound")?.campaign).toBe("c-4")
  })
})

describe("questions", () => {
  test("a question form is mapped to the contract's questions", async () => {
    const { harness, server } = await hunting()

    await askForm(harness)

    expect(server.requestPuts).toHaveLength(1)
    expect(server.requestPuts[0]).toMatchObject({
      id: "r-hunt-box-1-frm_1",
      body: {
        campaign: "c-3",
        machine: "hunt-box-1",
        session: "ses_hunter",
        kind: "question",
        questions: [
          {
            header: "Color",
            question: "Which color?",
            options: [
              { label: "red", description: "Warm" },
              { label: "blue", description: "Cool" },
            ],
            multiple: false,
            custom: true,
          },
          {
            header: "Sizes",
            question: "Which sizes?",
            options: [
              { label: "small", description: "S" },
              { label: "large", description: "L" },
            ],
            multiple: true,
            custom: true,
          },
        ],
      },
    })
  })

  test("non-question forms and other sessions are left alone", async () => {
    const { harness, server } = await hunting()
    const form = QUESTION_FORM()
    form.form.metadata.kind = "device-auth"

    await harness.event("form.created", form)
    await harness.event("form.created", { form: { ...QUESTION_FORM().form, sessionID: "ses_mine" } })

    expect(server.requestPuts).toEqual([])
  })

  test("an answered decision replies with the mapped keys and values", async () => {
    const { harness, server } = await hunting()
    await askForm(harness)
    server.mode.decisions = [
      { id: "r-hunt-box-1-frm_1", outcome: "answered", answers: [["red"], ["small", "large"]] },
    ]

    await harness.tick()

    expect(harness.formReplies).toEqual([
      { sessionID: "ses_hunter", formID: "frm_1", answer: { q0: "red", q1: ["small", "large"] } },
    ])
    expect(server.last().applied).toEqual([])
  })

  test("a refused or timed out question is cancelled with a message", async () => {
    const { harness, server } = await hunting()
    await askForm(harness)
    server.mode.decisions = [{ id: "r-hunt-box-1-frm_1", outcome: "expired" }]

    await harness.tick()

    expect(harness.formCancels).toHaveLength(1)
    expect(String(harness.formCancels[0]!.message).trim()).not.toBe("")
  })

  test("an unusable answer cancels the question instead of allowing it", async () => {
    const { harness, server } = await hunting()
    await askForm(harness)
    server.mode.decisions = [{ id: "r-hunt-box-1-frm_1", outcome: "answered", answers: [[], []] }]

    await harness.tick()

    expect(harness.formReplies).toEqual([])
    expect(harness.formCancels).toHaveLength(1)
    expect(String(harness.formCancels[0]!.message).trim()).not.toBe("")
  })

  test("a cancelled form withdraws the server request", async () => {
    const { harness, server } = await hunting()
    await askForm(harness)

    await harness.event("form.cancelled", { sessionID: "ses_hunter", id: "frm_1" })

    expect(server.requestDeletes).toEqual(["r-hunt-box-1-frm_1"])
  })
})

describe("server request limits", () => {
  test("a request id over 1 KiB is refused with the reason and not sent", async () => {
    const { harness, server } = await hunting()

    await askPermission(harness, { id: "p".repeat(1020) })

    expect(server.requestPuts).toEqual([])
    expect(harness.permissionReplies).toHaveLength(1)
    expect(harness.permissionReplies[0]!.decision).toBe("reject")
    expect(String(harness.permissionReplies[0]!.message)).toMatch(/request id.*1 KiB/)
  })

  test("a session id over 1 KiB is refused with the reason and not sent", async () => {
    const { harness, server, foreman } = await hunting()
    const longSession = `ses_${"s".repeat(1030)}`
    await harness.spawn(foreman, longSession, "hunter", "call_ok")

    await askPermission(harness, { id: "per_1", sessionID: longSession })

    expect(server.requestPuts).toEqual([])
    expect(harness.permissionReplies[0]).toMatchObject({ decision: "reject" })
    expect(String(harness.permissionReplies[0]!.message)).toMatch(/session.*1 KiB/)
  })

  test("a tool action over 16 KiB is refused and not sent", async () => {
    const { harness, server } = await hunting()

    await askPermission(harness, { action: over(16 * 1024) })

    expect(server.requestPuts).toEqual([])
    expect(harness.permissionReplies[0]).toMatchObject({ decision: "reject" })
    expect(String(harness.permissionReplies[0]!.message)).toMatch(/tool.*16 KiB/)
  })

  test("an empty target is refused and not sent", async () => {
    const { harness, server } = await hunting()
    await harness.before("ses_hunter", "shell", { command: "" }, "call_1")

    await askPermission(harness)

    expect(server.requestPuts).toEqual([])
    expect(harness.permissionReplies[0]).toMatchObject({ decision: "reject" })
    expect(String(harness.permissionReplies[0]!.message)).toMatch(/target is required/)
  })

  test("a shell target over 16 KiB is refused locally because the server cannot approve it", async () => {
    const { harness, server } = await hunting()
    const command = "a".repeat(16 * 1024 + 50)
    await harness.before("ses_hunter", "shell", { command }, "call_1")

    await askPermission(harness)

    expect(server.requestPuts).toEqual([])
    expect(harness.permissionReplies).toHaveLength(1)
    expect(harness.permissionReplies[0]).toMatchObject({ decision: "reject" })
    expect(String(harness.permissionReplies[0]!.message)).toMatch(/target.*16 KiB/)
    expect(String(harness.permissionReplies[0]!.message)).toMatch(/approv/i)
  })

  test("an overlong detail is still sent and the server's truncated copy is kept", async () => {
    const { harness, server } = await hunting()
    const detail = "b".repeat(4 * 1024 + 50)

    await askPermission(harness, { message: detail })

    expect(server.requestPuts).toHaveLength(1)
    expect(server.requestPuts[0]!.body.detail).toBe(detail)
    const pending = storedPending(harness, "r-hunt-box-1-per_1")
    expect(Buffer.byteLength(String(pending?.detail), "utf8")).toBe(4 * 1024)
    expect(harness.permissionReplies).toEqual([])
  })

  test("a server 400 refuses the permission with the reason and is not retried", async () => {
    const { harness, server } = await hunting()
    server.mode.requestFail = 400

    await askPermission(harness)
    await harness.tick()
    await harness.tick()

    expect(putAttempts(server)).toBe(1)
    expect(harness.permissionReplies).toHaveLength(1)
    expect(harness.permissionReplies[0]).toMatchObject({ decision: "reject" })
    expect(String(harness.permissionReplies[0]!.message)).toContain("made to fail")
    expect(harness.permissionReplies.some((one) => one.decision === "once")).toBe(false)
  })

  test("a failed local refusal after a 400 retries the refusal, not the PUT", async () => {
    const { harness, server } = await hunting()
    server.mode.requestFail = 400
    harness.failPermissionReply(1)

    await askPermission(harness)
    expect(harness.permissionReplies).toEqual([])
    expect(putAttempts(server)).toBe(1)

    await harness.tick()
    expect(putAttempts(server)).toBe(1)
    expect(harness.permissionReplies).toHaveLength(1)
    expect(harness.permissionReplies[0]).toMatchObject({ decision: "reject" })
    expect(String(harness.permissionReplies[0]!.message)).toContain("made to fail")
  })

  test("a server 400 cancels the question with the reason and is not retried", async () => {
    const { harness, server } = await hunting()
    server.mode.requestFail = 400

    await askForm(harness)
    await harness.tick()

    expect(putAttempts(server)).toBe(1)
    expect(harness.formCancels).toHaveLength(1)
    expect(harness.formCancels[0]).toMatchObject({ formID: "frm_1" })
    expect(String(harness.formCancels[0]!.message)).toContain("made to fail")
    expect(harness.formReplies).toEqual([])
  })
})

describe("question limits", () => {
  const base = (key: string, title: string, description = title, options: unknown[] = [{ label: "ok" }]) => ({
    key,
    title,
    description,
    type: "select",
    custom: true,
    options,
  })

  test("more than 64 questions cancels the form without cutting any", async () => {
    const { harness, server } = await hunting()
    const fields = Array.from({ length: 65 }, (_, index) => base(`q${index}`, `Question ${index}`))

    await askForm(harness, QUESTION_FORM(fields))

    expect(server.requestPuts).toEqual([])
    expect(harness.formCancels).toHaveLength(1)
    expect(String(harness.formCancels[0]!.message)).toMatch(/64/)
  })

  test("more than 256 options cancels the form without cutting any", async () => {
    const { harness, server } = await hunting()
    const options = Array.from({ length: 257 }, (_, index) => ({ label: `option ${index}`, description: "" }))

    await askForm(harness, QUESTION_FORM([base("q0", "Pick", "Pick one", options)]))

    expect(server.requestPuts).toEqual([])
    expect(harness.formCancels).toHaveLength(1)
    expect(String(harness.formCancels[0]!.message)).toMatch(/256/)
  })

  test.each([
    ["a question header", (long: string) => [base("q0", long, "Question")]],
    ["a question text", (long: string) => [base("q0", "Title", long)]],
    ["an option label", (long: string) => [base("q0", "Title", "Question", [{ label: long }])]],
    ["an option description", (long: string) => [base("q0", "Title", "Question", [{ label: "ok", description: long }])]],
  ])("%s over 16 KiB (even counted as UTF-8 bytes) cancels the form", async (_name, fields) => {
    const { harness, server } = await hunting()
    const long = over(16 * 1024)
    expect(long.length).toBeLessThan(16 * 1024)

    await askForm(harness, QUESTION_FORM(fields(long)))

    expect(server.requestPuts).toEqual([])
    expect(harness.formCancels).toHaveLength(1)
    expect(String(harness.formCancels[0]!.message)).toMatch(/16 KiB/)
  })

  test("a form id over 1 KiB cancels the form without sending it", async () => {
    const { harness, server } = await hunting()
    const form = QUESTION_FORM()
    form.form.id = "f".repeat(1030)

    await askForm(harness, form)

    expect(server.requestPuts).toEqual([])
    expect(harness.formCancels).toHaveLength(1)
    expect(String(harness.formCancels[0]!.message)).toMatch(/request id.*1 KiB/)
  })

  test("an empty question cancels instead of being sent for a 400", async () => {
    const { harness, server } = await hunting()

    await askForm(harness, QUESTION_FORM([base("q0", "", "")]))

    expect(server.requestPuts).toEqual([])
    expect(harness.formCancels).toHaveLength(1)
    expect(String(harness.formCancels[0]!.message)).toMatch(/question/i)
  })

  test("a question field without a key or an option without a label cancels instead of being dropped", async () => {
    const { harness, server } = await hunting()

    await askForm(harness, QUESTION_FORM([{ ...base("q0", "Title"), key: undefined }]))
    expect(server.requestPuts).toEqual([])
    expect(harness.formCancels).toHaveLength(1)
    expect(String(harness.formCancels[0]!.message)).toMatch(/key/i)

    harness.formCancels.length = 0
    await askForm(
      harness,
      QUESTION_FORM([
        {
          ...base("q1", "Title"),
          options: [{ value: "", label: "", description: "" }, { label: "ok" }],
        },
      ]),
    )
    expect(server.requestPuts).toEqual([])
    expect(harness.formCancels).toHaveLength(1)
    expect(String(harness.formCancels[0]!.message)).toMatch(/label/i)
  })
})

describe("uncertain PUT and decision lookup", () => {
  test("a permission whose PUT committed but lost its response is withdrawn when answered in OpenCode", async () => {
    const { harness, server } = await hunting()
    server.mode.requestFailAfterCommit = 500
    await askPermission(harness)
    expect(server.requestPuts).toHaveLength(1)
    expect(server.openIds()).toEqual(["r-hunt-box-1-per_1"])
    server.mode.requestFailAfterCommit = null

    await harness.event("permission.replied", { sessionID: "ses_hunter", requestID: "per_1" })

    expect(server.requestDeletes).toEqual(["r-hunt-box-1-per_1"])
    expect(server.openIds()).toEqual([])
  })

  test("a permission whose PUT committed but lost its response is withdrawn when its session goes", async () => {
    const { harness, server } = await hunting()
    server.mode.requestFailAfterCommit = 500
    await askPermission(harness)
    server.mode.requestFailAfterCommit = null

    await harness.event("session.deleted", { sessionID: "ses_hunter" })

    expect(server.requestDeletes).toEqual(["r-hunt-box-1-per_1"])
    expect(server.openIds()).toEqual([])
  })

  test("a permission whose PUT committed but lost its response is withdrawn when the local timer fires", async () => {
    const { harness, server } = await hunting()
    server.mode.requestFailAfterCommit = 500
    await askPermission(harness)
    server.mode.requestFailAfterCommit = null
    harness.clock.now += 31 * 60_000

    await harness.tick()

    expect(harness.permissionReplies[0]).toMatchObject({ requestID: "per_1", decision: "reject" })
    expect(String(harness.permissionReplies[0]!.message)).toContain("timed out")
    expect(server.requestDeletes).toEqual(["r-hunt-box-1-per_1"])
    expect(server.openIds()).toEqual([])
  })

  test("a decision whose open-ask lookup failed is retried, not marked applied", async () => {
    const server = fakeCampaignServer()
    const storage = memoryStorage()
    const first = await hunting(server, { storage })
    await askPermission(first.harness)
    await first.harness.stop()
    for (const [key, value] of storage.data) {
      if (!key.startsWith("zubug.campaign.v1:") || !value || typeof value !== "object") continue
      const state = value as { pending?: Record<string, unknown> }
      if (state.pending) state.pending = {}
      storage.data.set(key, state)
    }
    const again = await startCampaign(server, {
      storage,
      project: first.harness.project,
    })
    server.mode.decisions = [{ id: "r-hunt-box-1-per_1", outcome: "approved_once" }]
    const stateKey = [...storage.data.keys()].find((key) => key.startsWith("zubug.campaign.v1:"))!
    const sessions = Object.keys(((storage.data.get(stateKey) as { sessions?: Record<string, unknown> }).sessions) ?? {}).length
    again.failPermissionList(sessions)

    await again.tick()
    expect(again.permissionReplies).toEqual([])
    expect(server.last().applied).toEqual([])

    again.permissions.set("ses_hunter", [PERMISSION()])
    await again.tick()
    expect(again.permissionReplies).toEqual([
      { sessionID: "ses_hunter", requestID: "per_1", decision: "once" },
    ])
  })
})

describe("withdrawal fence", () => {
  test("a withdrawal waits for an in-flight retried PUT before deleting", async () => {
    const { harness, server } = await hunting()
    server.mode.requestFail = 500
    await askPermission(harness, { id: "per_1" })
    expect(putAttempts(server)).toBe(1)
    server.mode.requestFail = null
    let release!: () => void
    server.mode.requestPutGate = new Promise<void>((resolve) => {
      release = resolve
    })

    const ticking = harness.tick()
    await waitFor(() => putAttempts(server) === 2)
    harness.emitData("permission.replied", { sessionID: "ses_hunter", requestID: "per_1" })
    await waitFor(() => storedPending(harness, "r-hunt-box-1-per_1")?.closing === true)
    expect(deletes(server)).toBe(0)
    release()
    await ticking
    await waitFor(() => server.requestDeletes.includes("r-hunt-box-1-per_1"))
    await waitFor(() => storedPending(harness, "r-hunt-box-1-per_1") === undefined)
    expect(server.openIds()).toEqual([])
  })

  test("a withdrawal waits for the first PUT when it is sent on a later check-in", async () => {
    const { harness, server } = await hunting()
    server.mode.status = "down"
    await harness.tick()
    server.mode.status = "up"
    let release!: () => void
    server.mode.requestPutGate = new Promise<void>((resolve) => {
      release = resolve
    })

    await askPermission(harness)
    expect(putAttempts(server)).toBe(0)
    const ticking = harness.tick()
    await waitFor(() => putAttempts(server) === 1)
    harness.emitData("permission.replied", { sessionID: "ses_hunter", requestID: "per_1" })
    await waitFor(() => storedPending(harness, "r-hunt-box-1-per_1")?.closing === true)
    expect(deletes(server)).toBe(0)
    release()
    await ticking
    await waitFor(() => server.requestDeletes.includes("r-hunt-box-1-per_1"))
    await waitFor(() => storedPending(harness, "r-hunt-box-1-per_1") === undefined)
    expect(server.openIds()).toEqual([])
  })
})

describe("server response fields", () => {
  test("the server's deadline replaces the local permission timeout", async () => {
    const server = fakeCampaignServer()
    server.mode.requestDeadline = "2026-01-05T12:05:00Z"
    const { harness } = await hunting(server)
    await askPermission(harness)
    expect(harness.permissionReplies).toEqual([])

    harness.clock.now += 6 * 60_000
    await harness.tick()

    expect(harness.permissionReplies).toHaveLength(1)
    expect(harness.permissionReplies[0]).toMatchObject({ requestID: "per_1", decision: "reject" })
    expect(String(harness.permissionReplies[0]!.message)).toContain("timed out")
    expect(server.requestDeletes).toEqual(["r-hunt-box-1-per_1"])
  })

  test("a non-default campaign timeout sets both the server deadline and the local timeout", async () => {
    const server = fakeCampaignServer()
    server.mode.campaign = { ...CAMPAIGN, permission_timeout_minutes: 5 }
    const { harness } = await hunting(server)
    await askPermission(harness)
    expect(storedPending(harness, "r-hunt-box-1-per_1")?.deadline).toBe(Date.parse("2026-01-05T12:05:00Z"))

    harness.clock.now += 6 * 60_000
    await harness.tick()

    expect(harness.permissionReplies).toHaveLength(1)
    expect(String(harness.permissionReplies[0]!.message)).toContain("timed out")
  })

  test("the server's masked target and detail replace the raw request fields", async () => {
    const { harness, server } = await hunting()
    const secret = "sk-abcdefgh12345678"
    await harness.before(
      "ses_hunter",
      "shell",
      { command: `curl -H 'Authorization: ${secret}' https://app.example.com` },
      "call_1",
    )

    await askPermission(harness, { message: `using ${secret}` })

    expect(server.requestPuts[0]!.body.target).toContain(secret)
    const pending = storedPending(harness, "r-hunt-box-1-per_1")
    expect(String(pending?.target)).not.toContain(secret)
    expect(String(pending?.target)).toContain("sk-a...")
    expect(String(pending?.detail)).not.toContain(secret)
  })

  test("the server's redacted question text replaces the mapped question", async () => {
    const { harness, server } = await hunting()
    const secret = "sk-abcdefgh12345678"
    const form = QUESTION_FORM()
    form.form.fields[0].description = `Which ${secret} color?`

    await askForm(harness, form)

    expect(server.requestPuts[0]!.body.questions).toBeDefined()
    const pending = storedPending(harness, "r-hunt-box-1-frm_1")
    const questions = pending?.questions as Array<{ question?: string }> | undefined
    expect(questions?.[0]?.question ?? "").not.toContain(secret)
    expect(questions?.[0]?.question ?? "").toContain("sk-a...")
  })
})
