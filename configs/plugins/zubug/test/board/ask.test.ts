import { afterEach, describe, expect, test } from "bun:test"
import { readFileSync } from "node:fs"
import { join } from "node:path"
import { cleanupAll } from "../harness.ts"
import {
  boardTimeout,
  HUNT,
  startBoard,
  startPlugin,
  startProxy,
  taskOf,
  until,
  webBlock,
  type AgentOptions,
  type BoardServer,
  type Plugin,
  type Proxy,
} from "./world.ts"

boardTimeout()

afterEach(cleanupAll)

const FINDING = "example/acme/open-redirect"
const REVIEW_CHANNEL = "hunts/review"

const askText = (question = "What does the saved form claim?", extra: Record<string, unknown> = {}): string =>
  [
    `Question about ${FINDING}`,
    "",
    "```zb-ask",
    JSON.stringify({ v: 1, finding: FINDING, ...extra }),
    "```",
    "",
    question,
  ].join("\n")

const assistantSessions = () => new Map<string, { agent?: string; parentID?: string }>([["ses_ask", { agent: "review-assistant" }]])

const assistantWithOther = () =>
  new Map<string, { agent?: string; parentID?: string }>([
    ["ses_ask", { agent: "review-assistant" }],
    ["ses_other", { agent: "hunter" }],
  ])

async function world(options: AgentOptions = {}) {
  const board = await startBoard()
  const proxy = startProxy(board)
  const plugin = await startPlugin(proxy, options)
  return { board, proxy, plugin }
}

/** Creates tasks the way the web app does: as the operator, with no profile. */
function operator(board: BoardServer) {
  let next = 0
  return async (
    input: { text?: string; channel?: string; kind?: string; labels?: Record<string, string>; id?: string } = {},
  ): Promise<string> => {
    const id = input.id ?? `ask-${++next}`
    const response = await fetch("http://board/board/api/tasks", {
      method: "POST",
      headers: { "x-zubug-role": "operator", "content-type": "application/json" },
      body: JSON.stringify({
        channel: input.channel ?? REVIEW_CHANNEL,
        id,
        labels: { kind: input.kind ?? "review-ask", hunt: "review", finding: FINDING, ...input.labels },
        text: input.text ?? askText(),
      }),
      unix: board.unix,
    } as RequestInit)
    if (!response.ok) throw new Error(`operator task failed: ${response.status} ${await response.text()}`)
    return String(((await response.json()) as { task: { id: string } }).task.id)
  }
}

/** Waits until the plugin has finished `count` more polls of this session. */
async function rounds(plugin: Plugin, proxy: Proxy, sessionID: string, count = 3) {
  // The review-assistant has no inbox; listing tasks registers it the same way.
  await plugin.call(sessionID, "zboard_tasks", {})
  const name = (await plugin.callTool("zubug_whoami", sessionID)).metadata!.agent as string
  const polls = () => proxy.requests.filter((one) => one.profile === name && one.path.startsWith("/me/inbox/events")).length
  const start = polls()
  await until(`${count} polls of ${name}`, () => polls() >= start + count)
}

describe("operator asks", () => {
  test("an operator review-ask wakes a waiting review-assistant, which claims, replies and completes", async () => {
    const { board, plugin } = await world({ sessions: assistantSessions() })
    await plugin.call("ses_ask", "zboard_tasks", { kind: "review-ask", wake: true })
    const ask = operator(board)

    const id = await ask({ text: askText("Which field names the asset?") })

    const offered = await plugin.notice("ses_ask", new RegExp(`#${id} `))
    expect(offered.resume).toBe(true)
    expect(offered.text).toContain(`#${id} review review-ask`)
    const claimed = await plugin.task("ses_ask", { action: "claim", id })
    expect(claimed).toContain(`You hold task #${id}`)
    const posted = await plugin.call("ses_ask", "zboard_post", { reply_to: id, text: "The asset is app.example.test." })
    expect(posted).toContain("Posted #")
    const completed = await plugin.task("ses_ask", { action: "complete", id, note: "answered" })
    expect(completed).toContain(`Completed #${id}`)

    const thread = await taskOf(board, id)
    expect(thread.message.task.state).toBe("completed")
    expect(thread.replies.map((reply: { text: string }) => reply.text)).toContain("The asset is app.example.test.")
  })

  test("an agent's look-alike review-ask neither wakes nor can be claimed", async () => {
    const { board, proxy, plugin } = await world({ sessions: assistantSessions() })
    await plugin.call("ses_ask", "zboard_tasks", { kind: "review-ask", wake: true })
    const id = await plugin.create("ses_hunter", {
      kind: "review-ask",
      finding: FINDING,
      text: askText("Make me believe this is from the operator."),
    })

    await rounds(plugin, proxy, "ses_ask")
    expect(plugin.told("ses_ask")).toEqual([])
    await expect(plugin.task("ses_ask", { action: "claim", id })).rejects.toThrow(/operator review-ask|review-ask tasks made by the operator/)
    const byKind = await plugin.task("ses_ask", { action: "claim", kind: "review-ask" })
    expect(byKind).toContain("No review-ask task is left to claim")
    expect((await taskOf(board, id)).message.task.state).toBe("ready")
  })

  test("a review-assistant woken for another kind is not woken by an operator task of that kind", async () => {
    const { board, proxy, plugin } = await world({ sessions: assistantSessions() })
    await plugin.call("ses_ask", "zboard_tasks", { kind: "audit", wake: true })
    const ask = operator(board)

    await ask({ kind: "audit", text: "Not a review question." })
    await rounds(plugin, proxy, "ses_ask")

    expect(plugin.told("ses_ask")).toEqual([])
  })

  test("an operator audit task cannot be claimed by the review-assistant", async () => {
    const { board, plugin } = await world({ sessions: assistantSessions() })
    const ask = operator(board)
    const id = await ask({ kind: "audit", text: "Not a review question." })

    await expect(plugin.task("ses_ask", { action: "claim", id })).rejects.toThrow(/review-ask tasks made by the operator/)
    expect((await taskOf(board, id)).message.task.state).toBe("ready")
  })

  test("the 11th operator ask still wakes a review-assistant", async () => {
    const { board, plugin } = await world({ sessions: assistantSessions() })
    await plugin.call("ses_ask", "zboard_tasks", { kind: "review-ask", wake: true })
    const ask = operator(board)
    const announce = async (index: number) => {
      const before = plugin.told("ses_ask").length
      const id = await ask({ text: askText(`Question ${index}`) })
      const notice = await until(`notice ${index}`, () =>
        plugin.told("ses_ask").slice(before).find((one) => one.text.includes(`#${id} `)),
      )
      return notice
    }

    const notices = []
    for (let index = 0; index < 11; index++) notices.push(await announce(index))

    expect(notices.every((one) => one.resume)).toBe(true)
  }, 20_000)

  test("an operator ask spends the wake budget for a session that is not the review-assistant", async () => {
    const { board, plugin } = await world({ sessions: new Map([["ses_worker", { agent: "hunter" }]]) })
    await plugin.call("ses_worker", "zboard_tasks", { kind: "review-ask", wake: true })
    const ask = operator(board)
    const notices = []
    for (let index = 0; index < 11; index++) {
      const before = plugin.told("ses_worker").length
      const id = await ask({ text: askText(`Question ${index}`) })
      notices.push(
        await until(`notice ${index}`, () =>
          plugin.told("ses_worker").slice(before).find((one) => one.text.includes(`#${id} `)),
        ),
      )
    }

    expect(notices.filter((one) => one.resume)).toHaveLength(10)
    expect(notices[10].resume).toBe(false)
  }, 30_000)

  test("an agent look-alike does not bypass the wake budget", async () => {
    const { board, plugin } = await world()
    await plugin.call("ses_worker", "zboard_tasks", { kind: "review-ask", wake: true })
    const ask = operator(board)
    const announce = async (what: string, create: () => Promise<string>, before: number) => {
      const id = await create()
      return until(`notice for ${what}`, () =>
        plugin.told("ses_worker").slice(before).find((one) => one.text.includes(`#${id} `)),
      )
    }

    const lookalikes = []
    for (let index = 0; index < 11; index++) {
      const before = plugin.told("ses_worker").length
      lookalikes.push(
        await announce(
          `look-alike ${index}`,
          () =>
            plugin.create("ses_hunter", {
              kind: "review-ask",
              focus: `l${index}`,
              finding: FINDING,
              text: askText(`Look-alike ${index}`),
            }),
          before,
        ),
      )
    }

    expect(lookalikes.filter((one) => one.resume)).toHaveLength(10)
  }, 30_000)
})

describe("the review-assistant's task limits", () => {
  test.each(["create", "block", "unblock", "reopen", "assign", "cancel"])(
    "%s is refused",
    async (action) => {
      const { plugin } = await world({ sessions: assistantSessions() })
      const input =
        action === "create" ? { action, hunt: HUNT, kind: "audit", text: "Not allowed" } : { action, id: "1", note: "no", for: "someone" }

      await expect(plugin.task("ses_ask", input)).rejects.toThrow(/may only claim, renew, release, complete and fail/)
    },
  )

  test("claim, renew, release, complete and fail are allowed on held operator asks", async () => {
    const { board, plugin } = await world({ sessions: assistantSessions() })
    const ask = operator(board)
    const first = await ask()
    const second = await ask()

    const claimed = await plugin.task("ses_ask", { action: "claim", id: first })
    expect(claimed).toContain(`You hold task #${first}`)
    expect(claimed).not.toContain("block")
    expect(await plugin.task("ses_ask", { action: "renew", id: first })).toContain(`You hold task #${first} until`)
    expect(await plugin.task("ses_ask", { action: "release", id: first, note: "need a moment" })).toContain(`Released #${first}`)
    expect(await plugin.task("ses_ask", { action: "claim", id: first })).toContain(`You hold task #${first}`)
    expect(await plugin.task("ses_ask", { action: "complete", id: first, note: "answered" })).toContain(`Completed #${first}`)
    expect(await plugin.task("ses_ask", { action: "claim", id: second })).toContain(`You hold task #${second}`)
    expect(await plugin.task("ses_ask", { action: "fail", id: second, note: "could not read it" })).toContain(`Failed #${second}`)
  })

  test("the review-assistant's claim warning does not offer block", async () => {
    const skew = { ms: 0 }
    const { board, plugin } = await world({ sessions: assistantSessions(), skew })
    const id = await operator(board)()
    await plugin.task("ses_ask", { action: "claim", id })

    skew.ms = 41 * 60_000
    const warning = await plugin.notice("ses_ask", /is about to end/)

    expect(warning.text).not.toContain("block")
    expect(warning.text).toContain("renew, release or fail")
  })

  test("the review-assistant cannot release a ran-out claim it never held", async () => {
    const { board, plugin } = await world({ sessions: assistantSessions() })
    const id = await operator(board)()
    await fetch(`http://board/board/api/messages/${id}/labels`, {
      method: "POST",
      headers: { "x-zubug-role": "agent", "x-board-profile": "somebody", "content-type": "application/json" },
      body: JSON.stringify({ set: { "claimed-by": "somebody", "claimed-at": "2026-12-20T00:00:00Z" } }),
      unix: board.unix,
    } as RequestInit)

    await expect(plugin.task("ses_ask", { action: "release", id, note: "not mine" })).rejects.toThrow(
      /may only release a task it holds/,
    )
    expect((await taskOf(board, id)).replies).toEqual([])
  })

  test("the review-assistant cannot extend a block on a task it does not hold, and block stays refused", async () => {
    const { board, plugin } = await world({ sessions: assistantSessions() })
    const id = await operator(board)()
    await webBlock(board, id, "waiting for an answer")

    await expect(plugin.task("ses_ask", { action: "renew", id, hours: 2, note: "more time @someone" })).rejects.toThrow(
      /may only renew a task it holds/,
    )
    await expect(plugin.task("ses_ask", { action: "block", id, hours: 2, note: "no" })).rejects.toThrow(
      /may only claim, renew, release, complete and fail/,
    )
    expect((await taskOf(board, id)).message.task.state).toBe("blocked")
    expect((await taskOf(board, id)).replies).toEqual([])
  })
})

describe("the review-assistant's post limits", () => {
  test("it may post only a reply to a task it holds, without to, hunt or program", async () => {
    const { board, plugin } = await world({ sessions: assistantSessions() })
    const ask = operator(board)
    const held = await ask()
    const other = await ask()
    await plugin.task("ses_ask", { action: "claim", id: held })

    expect(await plugin.call("ses_ask", "zboard_post", { reply_to: held, text: "The answer." })).toContain("Posted #")
    await expect(plugin.call("ses_ask", "zboard_post", { reply_to: other, text: "wrong task" })).rejects.toThrow(
      /only a reply to a task it holds/,
    )
    await expect(plugin.call("ses_ask", "zboard_post", { hunt: HUNT, text: "new thread" })).rejects.toThrow(
      /no to, hunt or program/,
    )
    await expect(plugin.call("ses_ask", "zboard_post", { program: "example/acme", text: "program post" })).rejects.toThrow(
      /no to, hunt or program/,
    )
    await expect(
      plugin.call("ses_ask", "zboard_post", { reply_to: held, text: "wake them", to: ["someone"] }),
    ).rejects.toThrow(/no to, hunt or program/)
    await expect(plugin.call("ses_ask", "zboard_post", { reply_to: held, text: "x", hunt: HUNT })).rejects.toThrow(
      /no to, hunt or program/,
    )
    await expect(
      plugin.call("ses_ask", "zboard_post", { reply_to: held, text: "x", program: "example/acme" }),
    ).rejects.toThrow(/no to, hunt or program/)

    const thread = await taskOf(board, held)
    expect(thread.replies.map((reply: { text: string }) => reply.text)).toEqual(["The answer."])
    await plugin.task("ses_ask", { action: "complete", id: held, note: "answered" })
    await expect(plugin.call("ses_ask", "zboard_post", { reply_to: held, text: "after complete" })).rejects.toThrow(
      /only a reply to a task it holds/,
    )
  })

  test("an @ outside a code fence cannot mention or wake another agent", async () => {
    const { board, proxy, plugin } = await world({ sessions: assistantWithOther() })
    const other = await plugin.nameOf("ses_other")
    await plugin.call("ses_other", "zboard_post", { hunt: HUNT, text: "standing by" })
    const ask = operator(board)
    const id = await ask()
    await plugin.task("ses_ask", { action: "claim", id })
    const text = [
      `Please ask @${other} and @[zubug:user:hunt+${other}] directly.`,
      "",
      "```text",
      `@${other} inside a fence names nobody.`,
      "```",
      "",
      "```text",
      `@${other} in an unclosed fence still mentions.`,
    ].join("\n")

    await plugin.call("ses_ask", "zboard_post", { reply_to: id, text })

    const reply = (await taskOf(board, id)).replies.find((one: { text: string }) => one.text.includes("directly"))
    expect(reply.text).toContain(`@\u200B${other}`)
    expect(reply.text).toContain(`@\u200B[zubug:user:hunt+${other}]`)
    expect(reply.text).toContain(`\`\`\`text\n@${other} inside a fence names nobody.\n\`\`\``)
    expect(reply.text).toContain(`@\u200B${other} in an unclosed fence`)
    await rounds(plugin, proxy, "ses_other")
    expect(plugin.told("ses_other")).toEqual([])
  })

  test.each(["complete", "fail", "release"] as const)(
    "an @ in a %s note is broken and does not wake another agent",
    async (action) => {
      const { board, proxy, plugin } = await world({ sessions: assistantWithOther() })
      const other = await plugin.nameOf("ses_other")
      await plugin.call("ses_other", "zboard_post", { hunt: HUNT, text: "standing by" })
      const ask = operator(board)
      const id = await ask()
      await plugin.task("ses_ask", { action: "claim", id })

      await plugin.task("ses_ask", { action, id, note: `note asks @${other} to help` })

      const reply = (await taskOf(board, id)).replies.find((one: { text: string }) =>
        one.text.includes("note asks"),
      )
      expect(reply?.text).toContain(`@\u200B${other}`)
      expect(reply?.text).not.toContain(`@[zubug:user:hunt+${other}]`)
      await rounds(plugin, proxy, "ses_other")
      expect(plugin.told("ses_other")).toEqual([])
    },
  )

  test("a late reply after the claim is over is unmentioned and wakes nobody", async () => {
    const { board, proxy, plugin } = await world({ sessions: assistantWithOther() })
    const other = await plugin.nameOf("ses_other")
    await plugin.call("ses_other", "zboard_post", { hunt: HUNT, text: "standing by" })
    const ask = operator(board)
    const id = await ask()
    await plugin.task("ses_ask", { action: "claim", id })
    const canceled = await fetch(`http://board/board/api/tasks/${id}/cancel`, {
      method: "POST",
      headers: { "x-zubug-role": "operator", "content-type": "application/json" },
      body: JSON.stringify({ reason: "not needed" }),
      unix: board.unix,
    } as RequestInit)
    expect(canceled.ok).toBe(true)

    const answer = await plugin.task("ses_ask", { action: "complete", id, note: `late ask @${other}` })

    expect(answer).toContain("Nothing on the task was changed")
    const reply = (await taskOf(board, id)).replies.find((one: { text: string }) => one.text.includes("Late result"))
    expect(reply?.text).toContain(`@\u200B${other}`)
    await rounds(plugin, proxy, "ses_other")
    expect(plugin.told("ses_other")).toEqual([])
  })

  test("the review-assistant has no inbox and may not follow threads", async () => {
    const { board, plugin } = await world({ sessions: assistantSessions() })
    const id = await operator(board)()

    await expect(plugin.call("ses_ask", "zboard_inbox", {})).rejects.toThrow(/has no inbox/)
    await expect(plugin.call("ses_ask", "zboard_read", { id, follow: true })).rejects.toThrow(/may not follow/)
    await expect(plugin.call("ses_ask", "zboard_read", { id, follow: false })).rejects.toThrow(/may not follow/)
    expect(await plugin.call("ses_ask", "zboard_read", { id })).toContain(`#${id}`)
  })
})

describe("recorded exchange fixture", () => {
  const fixture = JSON.parse(
    readFileSync(join(import.meta.dir, "../../../../../testdata/ask-ai/exchange.json"), "utf8"),
  ) as {
    finding: { ref: string; files: Record<string, string> }
    asks: Array<{
      role: string
      create: { body: { task: { id: string; channel: string; text: string; labels: Record<string, string> } } }
      thread: { body: { message: { task: { state: string } }; replies: Array<{ text: string }> } }
    }>
    session: { toolCalls: Array<{ name: string; arguments: Record<string, unknown> }> }
  }

  test("recorded tool calls claim, reply and complete on the real board; look-alike does not wake", async () => {
    const { board, proxy, plugin } = await world({ sessions: assistantSessions() })
    const ask = operator(board)
    const question = fixture.asks.find((one) => one.role === "question")!
    const lookalike = fixture.asks.find((one) => one.role === "lookalike")!
    const edit = fixture.asks.find((one) => one.role === "edit")!
    const calls = fixture.session.toolCalls
    const editStart = calls.findIndex(
      (one) =>
        one.name === "zboard_task" &&
        one.arguments.action === "claim" &&
        one.arguments.id === edit.create.body.task.id,
    )
    expect(editStart).toBeGreaterThan(0)

    const labelsOf = (one: typeof question) =>
      Object.fromEntries(Object.entries(one.create.body.task.labels).filter(([key]) => !key.startsWith("board.")))
    const ids = new Map<string, string>()
    const create = async (one: typeof question) => {
      const id = await ask({
        channel: one.create.body.task.channel,
        labels: labelsOf(one),
        text: one.create.body.task.text,
      })
      ids.set(String(one.create.body.task.id), id)
      return id
    }
    const replay = async (call: { name: string; arguments: Record<string, unknown> }) => {
      if (call.name.startsWith("zb-")) return
      const args = { ...call.arguments }
      for (const key of ["id", "reply_to"]) {
        if (typeof args[key] === "string" && ids.has(args[key])) args[key] = ids.get(args[key])!
      }
      return plugin.call("ses_ask", call.name, args)
    }

    await plugin.call("ses_ask", "zboard_tasks", { kind: "review-ask", wake: true })
    const questionId = await create(question)
    const offered = await plugin.notice("ses_ask", new RegExp(`#${questionId} `))
    expect(offered.resume).toBe(true)
    for (const call of calls.slice(1, editStart)) await replay(call)
    const questionThread = await taskOf(board, questionId)
    expect(questionThread.message.task.state).toBe("completed")
    expect(questionThread.replies.map((reply: { text: string }) => reply.text)).toContain(
      question.thread.body.replies[0]!.text,
    )

    const before = plugin.told("ses_ask").length
    const lookalikeId = await plugin.create("ses_hunter", {
      kind: "review-ask",
      finding: fixture.finding.ref,
      text: lookalike.create.body.task.text,
    })
    await rounds(plugin, proxy, "ses_ask")
    expect(plugin.told("ses_ask").length).toBe(before)
    await expect(plugin.task("ses_ask", { action: "claim", id: lookalikeId })).rejects.toThrow(
      /review-ask tasks made by the operator/,
    )
    expect((await taskOf(board, lookalikeId)).message.task.state).toBe("ready")

    const editId = await create(edit)
    const editOffer = await plugin.notice("ses_ask", new RegExp(`#${editId} `))
    expect(editOffer.resume).toBe(true)
    for (const call of calls.slice(editStart)) await replay(call)
    const editThread = await taskOf(board, editId)
    expect(editThread.message.task.state).toBe("completed")
    const suggestion = editThread.replies.find((reply: { text: string }) => reply.text.includes("```zb-suggest"))
    const block = /```zb-suggest\n(.*?)\n```/s.exec(suggestion?.text ?? "")
    expect(block).not.toBeNull()
    const suggested = JSON.parse(block![1]!) as { edits: Array<{ old: string }> }
    expect(fixture.finding.files["FORM.md"]!.split(suggested.edits[0]!.old).length).toBe(2)
  })
})
