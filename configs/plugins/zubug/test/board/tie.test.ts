// Issue #384: a parent claims a task for its subagent, the plugin ties the
// claim to the child, and the child works under it without ever seeing the token.
import { afterEach, describe, expect, test } from "bun:test"
import { nameOf } from "../../lib/board.ts"
import { cleanupAll, memoryStorage } from "../harness.ts"
import {
  boardTimeout,
  HUNT,
  onBoard,
  setLabels,
  startBoard,
  startPlugin,
  startProxy,
  taskOf,
  until,
  type AgentOptions,
  type BoardServer,
  type Plugin,
  type Proxy,
} from "./world.ts"

boardTimeout()

afterEach(cleanupAll)

const PROGRAM = "example/acme"
const OTHER = "other/prog"

async function world(options: AgentOptions = {}) {
  const board = await startBoard()
  const proxy = startProxy(board)
  const plugin = await startPlugin(proxy, options)
  return { board, proxy, plugin }
}

const family = () =>
  new Map<string, { agent?: string; parentID?: string }>([
    ["ses_parent", { agent: "foreman" }],
    ["ses_child", { agent: "hunter", parentID: "ses_parent" }],
    ["ses_child2", { agent: "hunter", parentID: "ses_parent" }],
  ])

/** Waits until the plugin has finished `count` more polls of this session. */
async function rounds(plugin: Plugin, proxy: Proxy, sessionID: string, count = 3) {
  const name = await plugin.nameOf(sessionID)
  const polls = () => proxy.requests.filter((one) => one.profile === name && one.path.startsWith("/me/inbox/events")).length
  const start = polls()
  await until(`${count} polls of ${name}`, () => polls() >= start + count)
}

const follows = async (board: BoardServer, name: string) =>
  ((await onBoard(board, "/me/inbox/follows?limit=100", name)).follows ?? []) as Array<{ channel?: string; thread?: string }>

const threadsFollowed = async (board: BoardServer, name: string) =>
  (await follows(board, name)).flatMap((one) => one.thread ?? [])

/** The claim token the plugin saved for a session. */
function claimToken(plugin: Plugin, sessionID: string): string {
  for (const [key, value] of plugin.storage.data) {
    if (!key.startsWith("zubug.board.v1:")) continue
    const state = value as { sessions?: Record<string, { claims?: Array<{ token?: string }> }> }
    const token = state.sessions?.[sessionID]?.claims?.[0]?.token
    if (token) return token
  }
  throw new Error(`no claim token saved for ${sessionID}`)
}

/** Starts a subagent call for `childID` on `id`, as the host runs the subagent tool. */
async function startCall(plugin: Plugin, parentID: string, childID: string, id: string, callID: string) {
  const input = { agent: "hunter", prompt: `Take #${id}` }
  await plugin.executeBefore({ sessionID: parentID, tool: "subagent", input, id: callID })
  await plugin.executeAfter({
    sessionID: parentID,
    tool: "subagent",
    id: callID,
    input,
    status: "completed",
    result: { output: { sessionID: childID } },
  })
}

interface Schema {
  type?: string
  enum?: unknown[]
  properties?: Record<string, Schema>
  required?: string[]
  additionalProperties?: boolean
  items?: Schema
}

/** The subset of JSON Schema the host checks tool input against. */
function schemaErrors(schema: Schema, value: unknown, path = "$"): string[] {
  if (schema.type === "object") {
    if (typeof value !== "object" || value === null || Array.isArray(value)) return [`${path}: expected object`]
    const object = value as Record<string, unknown>
    const errors = (schema.required ?? []).filter((key) => !(key in object)).map((key) => `${path}.${key}: required`)
    for (const [key, item] of Object.entries(object)) {
      const property = schema.properties?.[key]
      if (!property) {
        if (schema.additionalProperties === false) errors.push(`${path}.${key}: additional property`)
        continue
      }
      errors.push(...schemaErrors(property, item, `${path}.${key}`))
    }
    return errors
  }
  if (schema.type === "string") {
    if (typeof value !== "string") return [`${path}: expected string`]
    if (schema.enum && !schema.enum.includes(value)) return [`${path}: not one of ${schema.enum.join(", ")}`]
    return []
  }
  if (schema.type === "integer") return Number.isInteger(value) ? [] : [`${path}: expected integer`]
  if (schema.type === "boolean") return typeof value === "boolean" ? [] : [`${path}: expected boolean`]
  if (schema.type === "array") {
    if (!Array.isArray(value)) return [`${path}: expected array`]
    if (!schema.items) return []
    return value.flatMap((item, index) => schemaErrors(schema.items!, item, `${path}[${index}]`))
  }
  return []
}

/** Calls a tool the way the host does: validate the input against its schema first. */
async function callAsHost(plugin: Plugin, sessionID: string, name: string, input: Record<string, unknown>): Promise<string> {
  const tool = plugin.tools.get(name)
  if (!tool) throw new Error(`no tool ${name}`)
  const errors = schemaErrors(tool.input as Schema, input)
  if (errors.length > 0) throw new Error(`Invalid input for tool ${name}: ${errors.join("; ")}`)
  return (await tool.execute(input, { sessionID })).content!
}

describe("a claim tied to a subagent", () => {
  test("the parent claims, the child renews with a note, and the parent completes while it runs", async () => {
    const { board, plugin } = await world({ sessions: family() })
    const id = await plugin.create("ses_maker")
    await plugin.startChild("ses_parent", "ses_child", id)
    plugin.emit("session.execution.started", "ses_child")

    const renewed = await plugin.task("ses_child", { action: "renew", id, note: "halfway" })
    expect(renewed).toContain(`You hold task #${id}`)
    expect((await taskOf(board, id)).message.labels.progress).toBe("halfway")

    const done = await plugin.task("ses_parent", { action: "complete", id, note: "done" })
    expect(done).toContain(`Completed #${id}`)
    expect((await taskOf(board, id)).message.task).toMatchObject({ state: "completed", result: "done" })
    await expect(plugin.task("ses_child", { action: "renew", id, note: "late" })).rejects.toThrow(
      "You have no task from your parent. Ask your parent for a task.",
    )
  })

  test("a subagent may only renew, release or request its task", async () => {
    const { plugin } = await world({ sessions: family() })
    const id = await plugin.create("ses_maker")
    await plugin.startChild("ses_parent", "ses_child", id)

    for (const action of ["claim", "create", "complete", "fail", "block", "assign", "cancel", "reopen", "unblock"]) {
      await expect(
        plugin.task("ses_child", { action, id, note: "x", text: "x", hunt: HUNT, kind: "poc-video" }),
      ).rejects.toThrow("A subagent may only renew or release its task, or request another from its parent.")
    }
  })

  test("the child never sees the claim token", async () => {
    const { plugin } = await world({ sessions: family() })
    const id = await plugin.create("ses_maker")
    const claimed = await plugin.task("ses_parent", { action: "claim", id })
    await startCall(plugin, "ses_parent", "ses_child", id, "call_token")
    const token = claimToken(plugin, "ses_parent")

    expect(token.length).toBeGreaterThan(0)
    expect(claimed).not.toContain(token)
    const outputs = [
      await plugin.task("ses_child", { action: "renew", id, note: "working" }),
      await plugin.call("ses_child", "zboard_tasks", {}),
      await plugin.call("ses_child", "zboard_read", { id }),
      await plugin.call("ses_child", "zboard_post", { reply_to: id, text: "progress" }),
      await plugin.task("ses_child", { action: "request", note: "more" }),
    ]
    for (const output of outputs) expect(output).not.toContain(token)
    for (const notice of plugin.told("ses_child")) expect(`${notice.description}\n${notice.text}`).not.toContain(token)
    const front = [...plugin.storage.data.entries()].find(([key]) => key.startsWith("zubug.board.front.v1:"))?.[1]
    expect(JSON.stringify((front as { sessions?: Record<string, unknown> })?.sessions?.ses_child)).not.toContain(token)
  })

  test("the child follows its task thread while tied and leaves it when the tie ends", async () => {
    const { board, proxy, plugin } = await world({ sessions: family() })
    const id = await plugin.create("ses_maker")
    await plugin.startChild("ses_parent", "ses_child", id)
    const child = await plugin.nameOf("ses_child")
    plugin.emit("session.execution.started", "ses_child")

    expect(await threadsFollowed(board, child)).toContain(id)
    await plugin.call("ses_other", "zboard_post", { reply_to: id, text: "a reply for the child" })
    const notice = await plugin.notice("ses_child", /a reply for the child/)
    expect(notice.resume).toBe(false)

    const before = plugin.told("ses_child").length
    await plugin.task("ses_parent", { action: "complete", id, note: "done" })
    expect(await threadsFollowed(board, child)).not.toContain(id)
    let toldDone = false
    for (let round = 0; round < 10 && !toldDone; round++) {
      await rounds(plugin, proxy, "ses_child", 1)
      toldDone = plugin.told("ses_child").slice(before).some((one) => one.text.includes("Done. done"))
    }
    if (!toldDone) throw new Error("the child was never told the parent's completion reply")
    await plugin.call("ses_other", "zboard_post", { reply_to: id, text: "after the tie" })
    await rounds(plugin, proxy, "ses_child")
    expect(plugin.told("ses_child").some((one) => one.text.includes("after the tie"))).toBe(false)
  })

  test("the child reads its task and posts in its task thread and program channel", async () => {
    const { plugin } = await world({ sessions: family() })
    const id = await plugin.create("ses_maker")
    const other = await plugin.create("ses_maker", { focus: "other" })
    await plugin.startChild("ses_parent", "ses_child", id)

    expect(await plugin.call("ses_child", "zboard_read", { id })).toContain("Record the proof")
    expect(await plugin.call("ses_child", "zboard_post", { reply_to: id, text: "progress" })).toContain("Posted #")
    const started = await plugin.call("ses_child", "zboard_post", { program: PROGRAM, text: "from the child" })
    expect(started).toContain("Posted #")
    const thread = /#(\d+)/.exec(started)![1]!
    expect(await plugin.call("ses_child", "zboard_post", { reply_to: thread, text: "a reply" })).toContain("Posted #")

    await expect(plugin.call("ses_child", "zboard_read", { id: other })).rejects.toThrow(
      "A subagent may read only its task thread and its program channel.",
    )
    await expect(plugin.call("ses_child", "zboard_post", { reply_to: other, text: "x" })).rejects.toThrow(
      "A subagent may post only in its task thread or its program channel.",
    )
    await expect(plugin.call("ses_child", "zboard_post", { hunt: HUNT, text: "x" })).rejects.toThrow(
      "A subagent may post only in its task thread or its program channel.",
    )
    await expect(plugin.call("ses_child", "zboard_post", { program: OTHER, text: "x" })).rejects.toThrow(
      "A subagent may post only in its task thread or its program channel.",
    )
    await expect(
      plugin.call("ses_child", "zboard_post", { reply_to: id, text: "x", to: ["someone"] }),
    ).rejects.toThrow("A subagent may post only in its task thread or its program channel: no to.")
    await expect(
      plugin.call("ses_child", "zboard_post", { program: PROGRAM, text: "x", to: ["someone"] }),
    ).rejects.toThrow("A subagent may post only in its task thread or its program channel: no to.")
  })

  test("an untied subagent cannot list or read tasks", async () => {
    const { plugin } = await world({ sessions: family() })
    const id = await plugin.create("ses_maker")

    await expect(plugin.call("ses_child", "zboard_tasks", {})).rejects.toThrow(
      "You have no task from your parent. Ask your parent for a task.",
    )
    await expect(plugin.call("ses_child", "zboard_read", { id })).rejects.toThrow(
      "You have no task from your parent. Ask your parent for a task.",
    )
  })

  test("the child releases early with a handoff note posted as the child", async () => {
    const { board, plugin } = await world({ sessions: family() })
    const id = await plugin.create("ses_maker")
    await plugin.startChild("ses_parent", "ses_child", id)
    const child = await plugin.nameOf("ses_child")

    const answer = await plugin.task("ses_child", { action: "release", id, note: "handing back" })

    expect(answer).toContain(`Released #${id}`)
    const { message, replies } = await taskOf(board, id)
    expect(message.task.state).toBe("ready")
    expect(message.labels["claimed-by"]).toBeUndefined()
    expect(replies.at(-1).text).toContain("Released. handing back")
    expect(nameOf(replies.at(-1).by.actor)).toBe(child)
    await expect(plugin.task("ses_child", { action: "renew", id, note: "late" })).rejects.toThrow(
      "You have no task from your parent. Ask your parent for a task.",
    )
  })

  test("the child lists only its program's tasks", async () => {
    const { board, plugin } = await world({ sessions: family() })
    const mine = await plugin.create("ses_maker", { focus: "mine" })
    const same = await plugin.create("ses_maker", { focus: "same" })
    const other = await plugin.create("ses_maker", { focus: "other" })
    await setLabels(board, other, { set: { program: OTHER } })
    await plugin.startChild("ses_parent", "ses_child", mine)

    const listed = await plugin.call("ses_child", "zboard_tasks", {})

    expect(listed).toContain(`#${mine} `)
    expect(listed).toContain(`#${same} `)
    expect(listed).not.toContain(`#${other} `)
  })
})

describe("the tie race", () => {
  test("the child's first board call waits for the tie", async () => {
    const { plugin } = await world({ sessions: family() })
    const id = await plugin.create("ses_maker")
    await plugin.task("ses_parent", { action: "claim", id })
    const input = { agent: "hunter", prompt: `Take #${id}` }
    await plugin.executeBefore({ sessionID: "ses_parent", tool: "subagent", input, id: "call_race" })

    let settled = false
    const renew = plugin.task("ses_child", { action: "renew", id, note: "early" }).then((answer) => {
      settled = true
      return answer
    })
    await Bun.sleep(50)
    expect(settled).toBe(false)
    await plugin.executeAfter({
      sessionID: "ses_parent",
      tool: "subagent",
      id: "call_race",
      input,
      status: "completed",
      result: { output: { sessionID: "ses_child" } },
    })

    expect(await renew).toContain(`You hold task #${id}`)
  })

  test("the child's first board call waits while the tie is being stored", async () => {
    let releaseGet!: () => void
    const getGate = new Promise<void>((resolve) => {
      releaseGet = resolve
    })
    let getSeen!: () => void
    const getStarted = new Promise<void>((resolve) => {
      getSeen = resolve
    })
    let gated = false
    const { plugin } = await world({
      sessions: family(),
      onSessionGet: async (sessionID) => {
        if (sessionID !== "ses_child" || gated) return
        gated = true
        getSeen()
        await getGate
      },
    })
    const id = await plugin.create("ses_maker")
    await plugin.task("ses_parent", { action: "claim", id })
    const input = { agent: "hunter", prompt: `Take #${id}` }
    await plugin.executeBefore({ sessionID: "ses_parent", tool: "subagent", input, id: "call_store" })

    const after = plugin.executeAfter({
      sessionID: "ses_parent",
      tool: "subagent",
      id: "call_store",
      input,
      status: "completed",
      result: { output: { sessionID: "ses_child" } },
    })
    await getStarted
    let settled = false
    const renew = plugin.task("ses_child", { action: "renew", id, note: "early" }).then((answer) => {
      settled = true
      return answer
    })
    await Bun.sleep(50)
    expect(settled).toBe(false)
    releaseGet()
    await after
    expect(await renew).toContain(`You hold task #${id}`)
  })

  test("a child with no tie is told to ask its parent", async () => {
    const { plugin } = await world({ sessions: family() })
    const id = await plugin.create("ses_maker")

    await expect(plugin.task("ses_child", { action: "renew", id, note: "x" })).rejects.toThrow(
      "You have no task from your parent. Ask your parent for a task.",
    )
  })

  test("a child whose tie never arrives is told to ask its parent", async () => {
    const { plugin } = await world({ sessions: family() })
    const id = await plugin.create("ses_maker")
    await plugin.task("ses_parent", { action: "claim", id })
    await plugin.executeBefore({
      sessionID: "ses_parent",
      tool: "subagent",
      input: { agent: "hunter", prompt: `Take #${id}` },
      id: "call_lost",
    })

    await expect(plugin.task("ses_child", { action: "renew", id, note: "x" })).rejects.toThrow(
      "You have no task from your parent. Ask your parent for a task.",
    )
  })

  test("two children cannot take one pending claim", async () => {
    const { plugin } = await world({ sessions: family() })
    const id = await plugin.create("ses_maker")
    await plugin.task("ses_parent", { action: "claim", id })
    const input = { agent: "hunter", prompt: `Take #${id}` }
    await plugin.executeBefore({ sessionID: "ses_parent", tool: "subagent", input, id: "call_one" })
    await plugin.executeBefore({ sessionID: "ses_parent", tool: "subagent", input, id: "call_two" })
    for (const [callID, childID] of [
      ["call_one", "ses_child"],
      ["call_two", "ses_child2"],
    ] as const) {
      await plugin.executeAfter({
        sessionID: "ses_parent",
        tool: "subagent",
        id: callID,
        input,
        status: "completed",
        result: { output: { sessionID: childID } },
      })
    }

    expect(await plugin.task("ses_child", { action: "renew", id, note: "mine" })).toContain(`You hold task #${id}`)
    await expect(plugin.task("ses_child2", { action: "renew", id, note: "mine" })).rejects.toThrow(
      "You have no task from your parent. Ask your parent for a task.",
    )
    await expect(plugin.call("ses_child2", "zboard_tasks", {})).rejects.toThrow(
      "You have no task from your parent. Ask your parent for a task.",
    )
  })

  test("a subagent call naming no task gets no claim", async () => {
    const { plugin } = await world({ sessions: family() })
    const id = await plugin.create("ses_maker")
    await plugin.task("ses_parent", { action: "claim", id })
    const input = { agent: "hunter", prompt: "hunt" }
    await plugin.executeBefore({ sessionID: "ses_parent", tool: "subagent", input, id: "call_none" })
    await plugin.executeAfter({
      sessionID: "ses_parent",
      tool: "subagent",
      id: "call_none",
      input,
      status: "completed",
      result: { output: { sessionID: "ses_child" } },
    })

    await expect(plugin.task("ses_child", { action: "renew", id, note: "x" })).rejects.toThrow(
      "You have no task from your parent. Ask your parent for a task.",
    )
    await startCall(plugin, "ses_parent", "ses_child2", id, "call_named")
    expect(await plugin.task("ses_child2", { action: "renew", id, note: "mine" })).toContain(`You hold task #${id}`)
  })
})

describe("one program and one task per child", () => {
  test("a second program is refused", async () => {
    const { board, plugin } = await world({ sessions: family() })
    const first = await plugin.create("ses_maker", { focus: "first" })
    const second = await plugin.create("ses_maker", { focus: "second" })
    await setLabels(board, second, { set: { program: OTHER } })
    await plugin.startChild("ses_parent", "ses_child", first)
    await plugin.task("ses_parent", { action: "claim", id: second })

    await expect(
      plugin.executeBefore({
        sessionID: "ses_parent",
        tool: "subagent",
        input: { agent: "hunter", sessionID: "ses_child", prompt: `Take #${second}` },
        id: "call_other",
      }),
    ).rejects.toThrow(`already holds a task of ${PROGRAM}; start a new subagent for another program.`)
  })

  test("a second claim while the child holds one is refused", async () => {
    const { plugin } = await world({ sessions: family() })
    const first = await plugin.create("ses_maker", { focus: "first" })
    const second = await plugin.create("ses_maker", { focus: "second" })
    await plugin.startChild("ses_parent", "ses_child", first)
    await plugin.task("ses_parent", { action: "claim", id: second })

    await expect(
      plugin.executeBefore({
        sessionID: "ses_parent",
        tool: "subagent",
        input: { agent: "hunter", sessionID: "ses_child", prompt: `Take #${second}` },
        id: "call_second",
      }),
    ).rejects.toThrow(`This subagent still holds #${first}; complete or release it before handing it #${second}.`)
  })

  test("a new subagent is allowed", async () => {
    const { plugin } = await world({ sessions: family() })
    const first = await plugin.create("ses_maker", { focus: "first" })
    const second = await plugin.create("ses_maker", { focus: "second" })
    await plugin.startChild("ses_parent", "ses_child", first)
    await plugin.task("ses_parent", { action: "claim", id: second })

    await startCall(plugin, "ses_parent", "ses_child2", second, "call_new")

    expect(await plugin.task("ses_child2", { action: "renew", id: second, note: "mine" })).toContain(
      `You hold task #${second}`,
    )
  })

  test("a task without a program lets the child hold only that task", async () => {
    const { board, plugin } = await world({ sessions: family() })
    const id = await plugin.create("ses_maker", { focus: "plain" })
    await setLabels(board, id, { unset: ["program"] })
    const other = await plugin.create("ses_maker", { focus: "other" })
    await plugin.startChild("ses_parent", "ses_child", id)

    await expect(plugin.task("ses_child", { action: "request", note: "more" })).rejects.toThrow(
      `#${id} has no program, so you can hold only this task. Ask your parent when it is done.`,
    )
    const listed = await plugin.call("ses_child", "zboard_tasks", {})
    expect(listed).toContain(`#${id} `)
    expect(listed).not.toContain(`#${other} `)
    await expect(plugin.call("ses_child", "zboard_post", { program: PROGRAM, text: "x" })).rejects.toThrow(
      "A subagent may post only in its task thread or its program channel.",
    )
  })
})

describe("asking for another claim", () => {
  test("the zboard_task schema accepts request for a subagent", async () => {
    const { plugin } = await world({ sessions: family() })
    const id = await plugin.create("ses_maker")
    await plugin.startChild("ses_parent", "ses_child", id)
    const tool = plugin.tools.get("zboard_task")!
    const schema = tool.input as Schema

    expect(tool.description).toContain("request")
    expect(schemaErrors(schema, { action: "request", note: "more" })).toEqual([])
    expect(schemaErrors(schema, { action: "renew", id, note: "working" })).toEqual([])
    expect(schemaErrors(schema, { action: "bogus" })).not.toEqual([])
    expect(await callAsHost(plugin, "ses_child", "zboard_task", { action: "request", note: "more" })).toContain(
      `Asked your parent for another task of ${PROGRAM}.`,
    )
  })

  test("the child asks its parent, which completes, claims the same program and resumes it", async () => {
    const { board, plugin } = await world({ sessions: family() })
    const first = await plugin.create("ses_maker", { focus: "first" })
    const second = await plugin.create("ses_maker", { focus: "second" })
    await plugin.startChild("ses_parent", "ses_child", first)
    const child = await plugin.nameOf("ses_child")

    const asked = await plugin.task("ses_child", { action: "request", note: "need more" })
    expect(asked).toContain(`Asked your parent for another task of ${PROGRAM}.`)
    const request = await until("the request to the parent", () =>
      plugin.told("ses_parent").find((one) => /asks for another task/.test(one.description)),
    )
    expect(request.text).toContain("session ses_child")
    expect(request.text).toContain(`#${first}`)
    expect(request.text).toContain(PROGRAM)
    expect(request.text).toContain("need more")
    expect(request.resume).toBe(true)
    const raw = plugin.syntheticCalls.find(
      (call) => call.sessionID === "ses_parent" && /asks for another task/.test(String(call.description)),
    )
    expect(raw?.delivery).toBe("steer")

    await plugin.task("ses_parent", { action: "complete", id: first, note: "done" })
    await plugin.task("ses_parent", { action: "claim", id: second })
    const input = { agent: "hunter", sessionID: "ses_child", prompt: `Take #${second}` }
    await plugin.executeBefore({ sessionID: "ses_parent", tool: "subagent", input, id: "call_resume" })
    await plugin.executeAfter({
      sessionID: "ses_parent",
      tool: "subagent",
      id: "call_resume",
      input,
      status: "completed",
      result: { output: { sessionID: "ses_child" } },
    })

    expect(await plugin.task("ses_child", { action: "renew", id: second, note: "on it" })).toContain(
      `You hold task #${second}`,
    )
    await expect(plugin.task("ses_child", { action: "renew", id: first, note: "old" })).rejects.toThrow(
      `You hold only #${second}, not #${first}.`,
    )
    const followed = await threadsFollowed(board, child)
    expect(followed).toContain(second)
    expect(followed).not.toContain(first)
  })

  test("a different program is refused on resume", async () => {
    const { board, plugin } = await world({ sessions: family() })
    const first = await plugin.create("ses_maker", { focus: "first" })
    const second = await plugin.create("ses_maker", { focus: "second" })
    await setLabels(board, second, { set: { program: OTHER } })
    await plugin.startChild("ses_parent", "ses_child", first)
    await plugin.task("ses_parent", { action: "complete", id: first, note: "done" })
    await plugin.task("ses_parent", { action: "claim", id: second })

    await expect(
      plugin.executeBefore({
        sessionID: "ses_parent",
        tool: "subagent",
        input: { agent: "hunter", sessionID: "ses_child", prompt: `Take #${second}` },
        id: "call_other",
      }),
    ).rejects.toThrow(`already holds a task of ${PROGRAM}; start a new subagent for another program.`)
  })
})

describe("restart and expiry", () => {
  test("the tie comes back after a restart", async () => {
    const board = await startBoard()
    const proxy = startProxy(board)
    const storage = memoryStorage()
    const sessions = family()
    const first = await startPlugin(proxy, { storage, sessions })
    const id = await first.create("ses_maker")
    await first.startChild("ses_parent", "ses_child", id)
    const child = await first.nameOf("ses_child")
    await first.stop()

    const again = await startPlugin(proxy, { storage, sessions, project: first.project })
    expect(await again.task("ses_child", { action: "renew", id, note: "after restart" })).toContain(
      `You hold task #${id}`,
    )
    expect(await threadsFollowed(board, child)).toContain(id)
    await again.task("ses_parent", { action: "complete", id, note: "done" })
    expect(await threadsFollowed(board, child)).not.toContain(id)
  })

  test("a dead child is not renewed, and a running one is", async () => {
    const skew = { ms: 0 }
    const { board, proxy, plugin } = await world({ skew, sessions: family() })
    const id = await plugin.create("ses_maker")
    await plugin.startChild("ses_parent", "ses_child", id, "call_dead", 30)
    const before = (await taskOf(board, id)).message.task.claim.until as string

    skew.ms = 16_000
    await rounds(plugin, proxy, "ses_child")
    expect((await taskOf(board, id)).message.task.claim.until).toBe(before)

    plugin.emit("session.execution.started", "ses_child")
    await until("the claim renewed", async () => {
      const now = (await taskOf(board, id)).message.task.claim.until as string
      return Date.parse(now) > Date.parse(before)
    })
  })

  test("a dead child's claim expires and the parent hears of it", async () => {
    const skew = { ms: 0 }
    const { board, plugin } = await world({ skew, sessions: family() })
    const id = await plugin.create("ses_maker")
    await plugin.startChild("ses_parent", "ses_child", id, "call_expire", 30)
    const child = await plugin.nameOf("ses_child")

    skew.ms = 31_000
    const expired = await plugin.notice("ses_parent", /ran out/)
    expect(expired.text).toContain(`#${id}`)
    await expect(plugin.task("ses_child", { action: "renew", id, note: "late" })).rejects.toThrow(
      "You have no task from your parent. Ask your parent for a task.",
    )
    expect(await threadsFollowed(board, child)).not.toContain(id)
  })

  test("the parent releases early when the child ends", async () => {
    const { board, plugin } = await world({ sessions: family() })
    const id = await plugin.create("ses_maker")
    await plugin.startChild("ses_parent", "ses_child", id)
    plugin.emit("session.execution.started", "ses_child")
    plugin.emit("session.execution.failed", "ses_child")

    const ended = await plugin.notice("ses_parent", /Subagent .* ended/)
    expect(ended.text).toContain(`It held #${id}. Complete or fail it with zboard_task, or release it with a note.`)
    const answer = await plugin.task("ses_parent", { action: "release", id, note: "the hunter died" })
    expect(answer).toContain(`Released #${id}`)
    const { message, replies } = await taskOf(board, id)
    expect(message.task.state).toBe("ready")
    expect(message.labels["claimed-by"]).toBeUndefined()
    expect(replies.at(-1).text).toContain("Released. the hunter died")
    expect(nameOf(replies.at(-1).by.actor)).toBe(await plugin.nameOf("ses_parent"))
    await expect(plugin.task("ses_child", { action: "renew", id, note: "late" })).rejects.toThrow(
      "You have no task from your parent. Ask your parent for a task.",
    )
  })
})
