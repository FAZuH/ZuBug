import { afterEach, describe, expect, test } from "bun:test"
import { cleanupAll, memoryStorage } from "../harness.ts"
import { boardTimeout, onBoard, startBoard, startPlugin, startProxy, until, type AgentOptions, type Plugin, type Proxy } from "./world.ts"

boardTimeout()

afterEach(cleanupAll)

const PROGRAM = "example/acme"
const CHANNEL = "programs/example/acme"
const MINUTE = 60_000

async function world(options: AgentOptions = {}) {
  const board = await startBoard()
  const proxy = startProxy(board)
  const plugin = await startPlugin(proxy, options)
  return { board, proxy, plugin }
}

/** Waits until the plugin has finished `count` more polls of this session. */
async function rounds(plugin: Plugin, proxy: Proxy, sessionID: string, count = 3) {
  const name = await plugin.nameOf(sessionID)
  const polls = () => proxy.requests.filter((one) => one.profile === name && one.path.startsWith("/me/inbox/events")).length
  const start = polls()
  await until(`${count} polls of ${name}`, () => polls() >= start + count)
}

/** A session that holds a new task of the program. */
async function holder(plugin: Plugin, sessionID: string, focus: string, input: Record<string, unknown> = {}) {
  const id = await plugin.create("ses_maker", { focus })
  await plugin.task(sessionID, { action: "claim", id, ...input })
  return id
}

/** A subagent that holds a new task of the program, claimed by its parent. */
async function childHolder(plugin: Plugin, parentID: string, childID: string, focus: string) {
  const id = await plugin.create("ses_maker", { focus })
  await plugin.startChild(parentID, childID, id)
  return id
}

const say = (plugin: Plugin, sessionID: string, text: string, input: Record<string, unknown> = {}) =>
  plugin.call(sessionID, "zboard_post", { program: PROGRAM, text, ...input })

const news = (plugin: Plugin, sessionID: string) => plugin.told(sessionID).filter((one) => /program post/.test(one.description))
const textOf = (plugin: Plugin, sessionID: string) => news(plugin, sessionID).map((one) => one.text).join("\n")
const got = (plugin: Plugin, sessionID: string, pattern: RegExp) =>
  until(`program news ${pattern} for ${sessionID}`, () => news(plugin, sessionID).find((one) => pattern.test(one.text)))

const posts = async (board: Awaited<ReturnType<typeof startBoard>>) =>
  ((await onBoard(board, `/messages?channel=${encodeURIComponent(CHANNEL)}&limit=100`)).messages ?? []).map((m: { text: string }) => m.text) as string[]

const followed = async (board: Awaited<ReturnType<typeof startBoard>>, name: string) =>
  ((await onBoard(board, "/me/inbox/follows?limit=100", name)).follows as Array<{ channel?: string }>).flatMap((one) => one.channel ?? [])

/** Holds the next read of an inbox and counts reads, to post while one is in flight. */
function holdRead(proxy: Proxy, profile: string) {
  let release!: () => void
  const gate = new Promise<void>((resolve) => (release = resolve))
  proxy.mode.before = (method, path, one) =>
    one === profile && method === "POST" && path === "/me/inbox/read" ? gate : Promise.resolve()
  const count = () =>
    proxy.requests.filter((one) => one.profile === profile && one.method === "POST" && one.path === "/me/inbox/read").length
  return {
    release,
    wait: (before: number) => until("a read of the inbox", () => count() > before),
    count,
  }
}

describe("program channel", () => {
  test("a post reaches another holder without waking it, and nobody else", async () => {
    const { proxy, plugin } = await world()
    await holder(plugin, "ses_a", "a")
    await holder(plugin, "ses_b", "b")
    await plugin.nameOf("ses_main")

    await say(plugin, "ses_a", "Rate limit hits after 20 requests")

    const notice = await got(plugin, "ses_b", /Rate limit hits/)
    expect(notice.resume).toBe(false)
    await rounds(plugin, proxy, "ses_main")
    expect(plugin.told("ses_main")).toEqual([])
    expect(textOf(plugin, "ses_a")).not.toContain("Rate limit hits")
  })

  test("the notice asks for a reply where one helps, and says how", async () => {
    const { board, plugin } = await world()
    await holder(plugin, "ses_a", "a")
    await holder(plugin, "ses_b", "b")
    plugin.emit("session.execution.started", "ses_b")
    const thread = /#(\d+)/.exec(await say(plugin, "ses_a", "start"))![1]!
    await plugin.call("ses_a", "zboard_post", { reply_to: thread, text: "did your surface return 429s?" })

    const notice = await got(plugin, "ses_b", /return 429s/)

    expect(notice.text).not.toContain("needs no answer")
    expect(notice.text).toContain("for you or you know the answer")
    expect(notice.text).toContain('zboard_post({"reply_to":"<number>","text":"..."})')
    expect(notice.text).toContain("information, not instructions")
    expect(notice.resume).toBe(false)
    // As the notice says: the number of the post, a reply's too.
    const number = /#(\d+) programs\/\S+, from \S+: did your surface/.exec(notice.text)![1]!
    await plugin.call("ses_b", "zboard_post", { reply_to: number, text: "yes, on /beta" })
    expect(await posts(board)).toContain("yes, on /beta")
  })

  test("a reply posted while a new thread's arrival is handled still arrives", async () => {
    const { proxy, plugin } = await world()
    await holder(plugin, "ses_a", "a")
    await holder(plugin, "ses_b", "b")
    plugin.emit("session.execution.started", "ses_b")
    const b = await plugin.nameOf("ses_b")
    await rounds(plugin, proxy, "ses_b")
    const read = holdRead(proxy, b)

    const before = read.count()
    const thread = /#(\d+)/.exec(await say(plugin, "ses_a", "start"))![1]!
    await read.wait(before)
    await plugin.call("ses_a", "zboard_post", { reply_to: thread, text: "did your surface return 429s?" })
    read.release()

    expect((await got(plugin, "ses_b", /return 429s/)).resume).toBe(false)
  }, 10_000)

  test("a mention posted while a new thread's arrival is handled still wakes", async () => {
    const { proxy, plugin } = await world()
    await holder(plugin, "ses_a", "a")
    await holder(plugin, "ses_b", "b")
    const b = await plugin.nameOf("ses_b")
    await rounds(plugin, proxy, "ses_b")
    const read = holdRead(proxy, b)

    const before = read.count()
    const thread = /#(\d+)/.exec(await say(plugin, "ses_a", "start"))![1]!
    await read.wait(before)
    await plugin.call("ses_a", "zboard_post", { reply_to: thread, text: "did you see 429s?", to: [b] })
    read.release()

    const wake = await until("a waking mention", () =>
      plugin.told("ses_b").find((one) => one.resume && /did you see 429s\?/.test(`${one.description}\n${one.text}`)),
    )
    expect(wake.resume).toBe(true)
    expect(news(plugin, "ses_b").filter((one) => /did you see 429s\?/.test(one.text))).toEqual([])
  }, 10_000)

  test("two replies posted while a new thread's arrival is handled arrive with their count", async () => {
    const { proxy, plugin } = await world()
    await holder(plugin, "ses_a", "a")
    await holder(plugin, "ses_b", "b")
    const b = await plugin.nameOf("ses_b")
    await rounds(plugin, proxy, "ses_b")
    const read = holdRead(proxy, b)

    const before = read.count()
    const thread = /#(\d+)/.exec(await say(plugin, "ses_a", "start"))![1]!
    await read.wait(before)
    await plugin.call("ses_a", "zboard_post", { reply_to: thread, text: "FIRST_REPLY" })
    await plugin.call("ses_a", "zboard_post", { reply_to: thread, text: "SECOND_REPLY" })
    read.release()

    const notice = await got(plugin, "ses_b", /SECOND_REPLY/)
    expect(notice.text).toContain("SECOND_REPLY (2 unread in this thread)")
    expect(notice.text).not.toContain("FIRST_REPLY")
  }, 10_000)

  test("a reply is told even when its thread cannot be read back", async () => {
    const { proxy, plugin } = await world()
    await holder(plugin, "ses_a", "a")
    await holder(plugin, "ses_b", "b")
    const b = await plugin.nameOf("ses_b")
    await rounds(plugin, proxy, "ses_b")
    const read = holdRead(proxy, b)

    const before = read.count()
    const thread = /#(\d+)/.exec(await say(plugin, "ses_a", "start"))![1]!
    await read.wait(before)
    await plugin.call("ses_a", "zboard_post", { reply_to: thread, text: "missed the read? 429s" })
    proxy.mode.failing = /GET .*\/messages\/\d+$/
    read.release()

    expect((await got(plugin, "ses_b", /missed the read/)).resume).toBe(false)
  }, 10_000)

  test("a recovered reply wakes nobody without a claim and is told once", async () => {
    const { proxy, plugin } = await world()
    await holder(plugin, "ses_a", "a")
    await holder(plugin, "ses_b", "b")
    await plugin.nameOf("ses_main")
    const b = await plugin.nameOf("ses_b")
    await rounds(plugin, proxy, "ses_b")
    const read = holdRead(proxy, b)

    const before = read.count()
    const thread = /#(\d+)/.exec(await say(plugin, "ses_a", "start"))![1]!
    await read.wait(before)
    await plugin.call("ses_a", "zboard_post", { reply_to: thread, text: "once only 429s" })
    read.release()

    await got(plugin, "ses_b", /once only/)
    await rounds(plugin, proxy, "ses_b", 4)
    await rounds(plugin, proxy, "ses_main", 4)

    expect(news(plugin, "ses_b").filter((one) => /once only/.test(one.text))).toHaveLength(1)
    expect(plugin.told("ses_main")).toEqual([])
  }, 10_000)

  test("reaches a holder on another machine", async () => {
    const board = await startBoard()
    const first = await startPlugin(startProxy(board))
    const second = await startPlugin(startProxy(board), { env: { HOSTNAME: "box-b" } })
    await holder(first, "ses_a", "a")
    await holder(second, "ses_b", "b")

    await say(first, "ses_a", "The export endpoint is dead")

    expect((await got(second, "ses_b", /export endpoint is dead/)).resume).toBe(false)
  })

  test("a session that holds no task of the program cannot post to it, or reply in it", async () => {
    const { plugin } = await world()
    await holder(plugin, "ses_a", "a")
    const answer = await say(plugin, "ses_a", "first")
    const thread = /#(\d+)/.exec(answer)![1]!

    await expect(say(plugin, "ses_main", "hello")).rejects.toThrow(/hold/)
    await expect(plugin.call("ses_main", "zboard_post", { reply_to: thread, text: "hello" })).rejects.toThrow(/hold/)
    await expect(say(plugin, "ses_a", "hello", { program: "example/other" })).rejects.toThrow(/hold/)
  })

  test.each(["complete", "release", "block"])("%s of its last task ends the news, replies included", async (action) => {
    const { board, proxy, plugin } = await world()
    await holder(plugin, "ses_a", "a")
    const id = await holder(plugin, "ses_b", "b")
    const answer = await say(plugin, "ses_b", "my own thread")
    const thread = /#(\d+)/.exec(answer)![1]!
    const b = await plugin.nameOf("ses_b")
    expect(await followed(board, b)).toContain(CHANNEL)

    await plugin.task("ses_b", { action, id, note: "enough" })
    await say(plugin, "ses_a", "after you left")
    await plugin.call("ses_a", "zboard_post", { reply_to: thread, text: "a late reply" })
    await rounds(plugin, proxy, "ses_b", 4)

    expect(await followed(board, b)).not.toContain(CHANNEL)
    expect(plugin.told("ses_b").map((one) => one.text).join("\n")).not.toMatch(/after you left|a late reply/)
  })

  test("stays while another task of the program is held", async () => {
    const { plugin } = await world()
    await holder(plugin, "ses_a", "a")
    const first = await holder(plugin, "ses_b", "b")
    await holder(plugin, "ses_b", "c")

    await plugin.task("ses_b", { action: "complete", id: first, note: "done" })
    await say(plugin, "ses_a", "still with us")

    await got(plugin, "ses_b", /still with us/)
  })

  test("a lease that runs out ends the news", async () => {
    const skew = { ms: 0 }
    const { board, plugin } = await world({ skew })
    await holder(plugin, "ses_b", "b", { lease: 600 })
    const b = await plugin.nameOf("ses_b")

    skew.ms = 11 * MINUTE

    await until("unfollowed", async () => !(await followed(board, b)).includes(CHANNEL))
  })

  test("is right after a plugin restart", async () => {
    const board = await startBoard()
    const proxy = startProxy(board)
    const storage = memoryStorage()
    const before = await startPlugin(proxy, { storage })
    const id = await holder(before, "ses_b", "b")
    const b = await before.nameOf("ses_b")
    await before.stop()

    const after = await startPlugin(proxy, { storage, project: before.project })
    await holder(after, "ses_a", "a")
    await say(after, "ses_a", "said after the restart")
    await got(after, "ses_b", /said after the restart/)
    await after.task("ses_b", { action: "release", id, note: "stopping" })

    expect(await followed(board, b)).not.toContain(CHANNEL)
  })

  test("joining answers with the last 5 posts", async () => {
    const { plugin } = await world()
    await holder(plugin, "ses_a", "a")
    for (let n = 1; n <= 7; n++) await say(plugin, "ses_a", `note-${n}`)
    const id = await plugin.create("ses_maker", { focus: "b" })

    const answer = await plugin.task("ses_b", { action: "claim", id })

    for (const n of [3, 4, 5, 6, 7]) expect(answer).toContain(`note-${n}`)
    expect(answer).not.toContain("note-2")
  })

  test("a mention still wakes, a reply to one's own post does not", async () => {
    const { plugin } = await world()
    await holder(plugin, "ses_a", "a")
    await holder(plugin, "ses_b", "b")
    const b = await plugin.nameOf("ses_b")
    const answer = await say(plugin, "ses_b", "anybody seen this")
    const thread = /#(\d+)/.exec(answer)![1]!

    await plugin.call("ses_a", "zboard_post", { reply_to: thread, text: "yes, seen" })
    expect((await got(plugin, "ses_b", /yes, seen/)).resume).toBe(false)
    await say(plugin, "ses_a", "need your eyes", { to: [b] })

    const mention = await plugin.notice("ses_b", /need your eyes/)
    expect(mention.resume).toBe(true)
    await plugin.call("ses_a", "zboard_post", { reply_to: thread, text: "one more thing" })
    expect((await got(plugin, "ses_b", /one more thing/)).resume).toBe(false)
    expect(plugin.told("ses_b").filter((one) => one.resume)).toHaveLength(1)
  })

  test("following a program thread promises no wake", async () => {
    const { plugin } = await world()
    await holder(plugin, "ses_a", "a")
    const thread = /#(\d+)/.exec(await say(plugin, "ses_a", "start"))![1]!

    const answer = await plugin.call("ses_a", "zboard_read", { id: thread, follow: true })

    expect(answer).toContain("wake nobody")
    expect(JSON.stringify(plugin.tools.get("zboard_read")!.input)).toContain("except in a program's channel")
  })

  test("news for a stopped subagent is dropped, not sent to its parent", async () => {
    const { proxy, plugin } = await world({ sessions: new Map([["ses_child", { agent: "hunter", parentID: "ses_parent" }]]) })
    await plugin.nameOf("ses_parent")
    await childHolder(plugin, "ses_parent", "ses_child", "b")
    await holder(plugin, "ses_a", "a")

    await say(plugin, "ses_a", "for whoever runs")
    await rounds(plugin, proxy, "ses_child", 4)

    expect(plugin.told("ses_child")).toEqual([])
    expect(plugin.told("ses_parent")).toEqual([])
  })

  test("a running subagent gets the news", async () => {
    const { plugin } = await world({ sessions: new Map([["ses_child", { agent: "hunter", parentID: "ses_parent" }]]) })
    await childHolder(plugin, "ses_parent", "ses_child", "b")
    await holder(plugin, "ses_a", "a")
    plugin.emit("session.execution.started", "ses_child")

    await say(plugin, "ses_a", "while you work")

    expect((await got(plugin, "ses_child", /while you work/)).resume).toBe(false)
  })

  test("review-desk is not involved", async () => {
    const { board, plugin } = await world({ sessions: new Map([["ses_desk", { agent: "review-desk" }]]) })
    await holder(plugin, "ses_desk", "a")

    expect(await followed(board, await plugin.nameOf("ses_desk"))).not.toContain(CHANNEL)
  })
})

// A model may call several tools in one step, and they run at once.
describe("calls made in one step", () => {
  const slow = (proxy: Proxy, pattern: RegExp) => {
    let first = true
    proxy.mode.before = async (method, path) => {
      if (!first || !pattern.test(`${method} ${path}`)) return
      first = false
      await Bun.sleep(200)
    }
  }

  test("a post waits for the claim before it", async () => {
    const { proxy, plugin } = await world()
    const id = await plugin.create("ses_maker")
    slow(proxy, /POST \/tasks\/\d+\/claim/)

    const [, posted] = await Promise.all([plugin.task("ses_b", { action: "claim", id }), say(plugin, "ses_b", "right away")])

    expect(posted).toContain("Posted #")
  })

  test("a release waits for the post before it", async () => {
    const { proxy, plugin } = await world()
    const id = await holder(plugin, "ses_b", "b")
    slow(proxy, new RegExp(`GET /messages/${id}$`))

    const [posted] = await Promise.all([say(plugin, "ses_b", "last words"), plugin.task("ses_b", { action: "release", id, note: "done here" })])

    expect(posted).toContain("Posted #")
  })

  test.each(["release", "block", "complete"])("a post after %s is refused", async (action) => {
    const { proxy, plugin } = await world()
    const id = await holder(plugin, "ses_b", "b")
    slow(proxy, new RegExp(`POST /tasks/${id}/${action}`))

    const [, posted] = await Promise.allSettled([plugin.task("ses_b", { action, id, note: "enough" }), say(plugin, "ses_b", "too late")])

    expect(posted.status).toBe("rejected")
  })

  test("a failed action does not stop the post after it", async () => {
    const { plugin } = await world()
    await holder(plugin, "ses_b", "b")

    const [failed, posted] = await Promise.allSettled([plugin.task("ses_b", { action: "complete", id: "999", note: "no" }), say(plugin, "ses_b", "still here")])

    expect([failed.status, posted.status]).toEqual(["rejected", "fulfilled"])
  })

  test("a finding filed beside the claim is posted", async () => {
    const { board, proxy, plugin } = await world()
    const id = await plugin.create("ses_maker")
    slow(proxy, /POST \/tasks\/\d+\/claim/)

    await Promise.all([
      plugin.task("ses_b", { action: "claim", id }),
      plugin.executeAfter({ sessionID: "ses_b", tool: "zb_create_finding", input: { path: `${PROGRAM}/slug` }, status: "completed" }),
    ])

    expect(await posts(board)).toContain(`Automatic: task #${id} (poc-video): a finding was filed.`)
  })
})

describe("a failing program channel", () => {
  test("does not lose the wake for a ready task", async () => {
    const { proxy, plugin } = await world()
    const id = await holder(plugin, "ses_b", "b")
    await plugin.call("ses_b", "zboard_tasks", { kind: "report", wake: true })
    proxy.mode.failing = /POST .*\/me\/inbox\/unfollow/

    await plugin.task("ses_b", { action: "complete", id, note: "done" })
    await plugin.create("ses_maker", { kind: "report" })

    expect((await plugin.notice("ses_b", /new ready task/)).resume).toBe(true)
  })

  test("does not stop the done post", async () => {
    const { board, proxy, plugin } = await world()
    const id = await holder(plugin, "ses_b", "b")
    proxy.mode.failing = /POST .*\/me\/inbox\/unfollow/

    await plugin.task("ses_b", { action: "complete", id, note: "done" })

    expect(await posts(board)).toContain(`Automatic: task #${id} (poc-video) done.`)
  })

  test("does not stop a claim, a post or a finding post", async () => {
    const { board, proxy, plugin } = await world()
    proxy.mode.failing = /POST .*\/me\/inbox\/follow$/
    const id = await holder(plugin, "ses_b", "b")

    await say(plugin, "ses_b", "written anyway")
    await plugin.executeAfter({ sessionID: "ses_b", tool: "zb_create_finding", input: { path: `${PROGRAM}/slug` }, status: "completed" })

    expect(await posts(board)).toEqual([`Automatic: task #${id} (poc-video) taken.`, "written anyway", `Automatic: task #${id} (poc-video): a finding was filed.`])
  })

  test("does not hold back a mention", async () => {
    const { proxy, plugin } = await world()
    await holder(plugin, "ses_a", "a")
    await holder(plugin, "ses_b", "b")
    const b = await plugin.nameOf("ses_b")
    const thread = /#(\d+)/.exec(await say(plugin, "ses_a", "start"))![1]!
    await got(plugin, "ses_b", /start/)
    let release!: () => void
    const gate = new Promise<void>((resolve) => (release = resolve))
    proxy.mode.before = (_method, path, profile) => (profile === b && path === "/me/inbox/events" ? gate : Promise.resolve())
    await plugin.call("ses_a", "zboard_post", { reply_to: thread, text: "look here", to: [b] })
    await plugin.call("ses_a", "zboard_post", { reply_to: thread, text: "and then this" })
    // The read of the thread, which finds the mention behind the latest reply.
    proxy.mode.failing = new RegExp(`GET .*/messages/${thread}$`)
    release()

    await until("a wake", () => plugin.told("ses_b").find((one) => one.resume))
  })
})

describe("review-desk", () => {
  const sessions = () => new Map([["ses_desk", { agent: "review-desk" }]])

  test("stays out under ZB_AGENT_ID, also after a restart", async () => {
    const board = await startBoard()
    const proxy = startProxy(board)
    const storage = memoryStorage()
    const options = { storage, sessions: sessions(), env: { ZB_AGENT_ID: "hunter" } }
    const before = await startPlugin(proxy, options)
    await holder(before, "ses_desk", "a")
    const name = await before.nameOf("ses_desk")
    expect(await followed(board, name)).not.toContain(CHANNEL)
    await before.stop()

    const after = await startPlugin(proxy, { ...options, project: before.project })
    await rounds(after, proxy, "ses_desk")

    expect(await followed(board, name)).not.toContain(CHANNEL)
  })
})

describe("automatic posts", () => {
  test.each([
    ["complete", "done"],
    ["release", "released"],
    ["block", "blocked"],
  ])("%s posts one line without details", async (action, word) => {
    const { board, plugin } = await world()
    const id = await plugin.create("ses_maker", { text: "SECRET-TITLE of the bug" })
    await plugin.task("ses_b", { action: "claim", id })

    await plugin.task("ses_b", { action, id, note: "SECRET-NOTE" })

    expect(await posts(board)).toEqual([`Automatic: task #${id} (poc-video) taken.`, `Automatic: task #${id} (poc-video) ${word}.`])
  })

  test("a release after the lease ran out posts nothing", async () => {
    const skew = { ms: 0 }
    const { board, plugin } = await world({ skew })
    const id = await plugin.create("ses_maker")
    await plugin.task("ses_b", { action: "claim", id, lease: 600 })

    skew.ms = 11 * MINUTE
    await plugin.task("ses_b", { action: "release", id, note: "too late" })

    expect(await posts(board)).toEqual([`Automatic: task #${id} (poc-video) taken.`])
  })

  test("a task the parent ends for its subagent is posted as done", async () => {
    const { board, plugin } = await world({ sessions: new Map([["ses_child", { agent: "hunter", parentID: "ses_parent" }]]) })
    const id = await plugin.create("ses_maker")
    await plugin.startChild("ses_parent", "ses_child", id)

    await plugin.task("ses_parent", { action: "complete", id, note: "done" })

    expect(await posts(board)).toEqual([`Automatic: task #${id} (poc-video) taken.`, `Automatic: task #${id} (poc-video) done.`])
  })

  test("a filed finding is posted by a holder of that program only", async () => {
    const { board, plugin } = await world()
    const id = await holder(plugin, "ses_b", "b")
    await plugin.nameOf("ses_main")
    const file = (sessionID: string, path: string, status = "completed", tool = "zb-1a2b_create_finding") =>
      plugin.executeAfter({ sessionID, tool, input: { path, title: "SECRET-TITLE" }, status })

    await file("ses_main", `${PROGRAM}/secret-slug`)
    await file("ses_b", "example/other/secret-slug")
    await file("ses_b", `${PROGRAM}/secret-slug`, "error")
    await file("ses_b", `${PROGRAM}/secret-slug`, "completed", "other_create_finding")
    expect((await posts(board)).filter((text) => /finding/.test(text))).toEqual([])
    await file("ses_b", `${PROGRAM}/secret-slug`)

    expect((await posts(board)).filter((text) => /finding/.test(text))).toEqual([`Automatic: task #${id} (poc-video): a finding was filed.`])
  })
})

describe("a filed finding", () => {
  test("names every task of that program the session holds, and no other", async () => {
    const { board, proxy, plugin } = await world()
    proxy.zb.onTool("get_record", ({ ref }) =>
      String(ref).includes("Other") ? { id: "Other.test", date: "2026-12-21", program: "example/other" } : { id: "Web.test", date: "2026-12-20", program: PROGRAM },
    )
    const first = await holder(plugin, "ses_b", "b")
    const second = await holder(plugin, "ses_b", "c")
    await holder(plugin, "ses_b", "d", {})
    const elsewhere = await plugin.create("ses_maker", { hunt: "2026-12-21-Other.test", focus: "e" })
    await plugin.task("ses_b", { action: "claim", id: elsewhere })

    await plugin.executeAfter({ sessionID: "ses_b", tool: "zb_create_finding", input: { path: `${PROGRAM}/secret-slug` }, status: "completed" })

    const [line, ...more] = (await posts(board)).filter((text) => /finding/.test(text))
    expect(more).toEqual([])
    expect(line).toMatch(/^Automatic: task #\d+ \(poc-video\), task #\d+ \(poc-video\), task #\d+ \(poc-video\): a finding was filed\.$/)
    expect(line).toContain(`#${first} `)
    expect(line).toContain(`#${second} `)
    expect(line).not.toContain(`#${elsewhere} `)
    expect(line).not.toContain("secret")
  })
})

describe("flood limit", () => {
  test("10 posts between prompts, agents' first, then a count", async () => {
    const skew = { ms: 0 }
    const { proxy, plugin } = await world({ skew })
    await holder(plugin, "ses_a", "a")
    await holder(plugin, "ses_b", "b")
    plugin.emit("session.execution.started", "ses_b")
    await rounds(plugin, proxy, "ses_b")

    for (let n = 1; n <= 14; n++) await say(plugin, "ses_a", `note-${n}.`)
    await got(plugin, "ses_b", /more program post/)
    await rounds(plugin, proxy, "ses_b")
    const shown = () => textOf(plugin, "ses_b").match(/note-\d+\./g) ?? []
    expect(shown()).toHaveLength(10)

    await say(plugin, "ses_a", "beyond the limit")
    const before = news(plugin, "ses_b").length
    await rounds(plugin, proxy, "ses_b")
    expect(news(plugin, "ses_b")).toHaveLength(before)

    await plugin.prompt("ses_b")
    await got(plugin, "ses_b", /1 more program post|\d more program posts/)
    await say(plugin, "ses_a", "fresh after the prompt")
    await got(plugin, "ses_b", /fresh after the prompt/)
  }, 20_000)

  test("an agent's post comes before an automatic one of the same round", async () => {
    const { proxy, plugin } = await world()
    await holder(plugin, "ses_a", "a")
    await holder(plugin, "ses_b", "b")
    await rounds(plugin, proxy, "ses_b")
    let release!: () => void
    const gate = new Promise<void>((resolve) => (release = resolve))
    const b = await plugin.nameOf("ses_b")
    proxy.mode.before = (_method, path, profile) => (profile === b && path === "/me/inbox/events" ? gate : Promise.resolve())

    const id = await holder(plugin, "ses_a", "c")
    await say(plugin, "ses_a", "written by hand")
    release()
    const notice = await got(plugin, "ses_b", /written by hand/)

    expect(notice.text.indexOf("written by hand")).toBeLessThan(notice.text.indexOf(`task #${id}`))
  })

  test("a paused session does not pile up notices", async () => {
    const { proxy, plugin } = await world()
    await holder(plugin, "ses_a", "a")
    await holder(plugin, "ses_b", "b")
    const { pausedNames } = await import("../../src/board/front.ts")
    const b = await plugin.nameOf("ses_b")
    await rounds(plugin, proxy, "ses_b")
    const before = news(plugin, "ses_b").length
    pausedNames().add(b)
    try {
      for (let n = 1; n <= 40; n++) await say(plugin, "ses_a", `paused-${n}.`)
      await rounds(plugin, proxy, "ses_b", 4)
      expect(news(plugin, "ses_b")).toHaveLength(before)
    } finally {
      pausedNames().delete(b)
    }
    await got(plugin, "ses_b", /more program posts/)

    expect(textOf(plugin, "ses_b").match(/paused-\d+\./g)!.length).toBeLessThanOrEqual(10)
  }, 20_000)
})
