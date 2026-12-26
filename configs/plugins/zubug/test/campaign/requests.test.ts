// Permissions, questions and needs-you requests: what goes to the server, what
// is applied back, and what is never done (never "always", never auto-approved offline).
import { afterEach, describe, expect, test } from "bun:test"
import { cleanupAll, memoryStorage } from "../harness.ts"
import { CAMPAIGN, fakeCampaignServer, startCampaign } from "./fake.ts"

afterEach(cleanupAll)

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
