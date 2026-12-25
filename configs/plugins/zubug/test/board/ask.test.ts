import { afterEach, describe, expect, test } from "bun:test"
import { cleanupAll } from "../harness.ts"
import {
  HUNT,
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
  const name = await plugin.nameOf(sessionID)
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

  test("an operator ask does not spend the wake budget, and an agent look-alike does not bypass it", async () => {
    const { board, plugin } = await world()
    await plugin.call("ses_worker", "zboard_tasks", { kind: "review-ask", wake: true })
    const ask = operator(board)
    const announce = async (what: string, create: () => Promise<string>, before: number) => {
      const id = await create()
      return until(`notice for ${what}`, () =>
        plugin.told("ses_worker").slice(before).find((one) => one.text.includes(`#${id} `)),
      )
    }

    for (let index = 0; index < 11; index++) {
      const before = plugin.told("ses_worker").length
      const notice = await announce(`operator ${index}`, () => ask({ text: askText(`Question ${index}`) }), before)
      expect(notice.resume).toBe(true)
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

    expect(await plugin.task("ses_ask", { action: "claim", id: first })).toContain(`You hold task #${first}`)
    expect(await plugin.task("ses_ask", { action: "renew", id: first })).toContain(`You hold task #${first} until`)
    expect(await plugin.task("ses_ask", { action: "release", id: first, note: "need a moment" })).toContain(`Released #${first}`)
    expect(await plugin.task("ses_ask", { action: "claim", id: first })).toContain(`You hold task #${first}`)
    expect(await plugin.task("ses_ask", { action: "complete", id: first, note: "answered" })).toContain(`Completed #${first}`)
    expect(await plugin.task("ses_ask", { action: "claim", id: second })).toContain(`You hold task #${second}`)
    expect(await plugin.task("ses_ask", { action: "fail", id: second, note: "could not read it" })).toContain(`Failed #${second}`)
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
    const { board, proxy, plugin } = await world({ sessions: assistantSessions() })
    const other = await plugin.nameOf("ses_other")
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
})
