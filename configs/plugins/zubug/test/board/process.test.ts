// What holds for the whole process: how many requests a round makes, what comes
// back after a restart, and that another board front beside this one stays apart.
import { afterEach, describe, expect, test } from "bun:test"
import { RUNTIME_VERSION, startWatcher } from "../../lib/watcher.ts"
import { boardWording } from "../../lib/notices.ts"
import { systemClock } from "../../lib/host.ts"
import { cleanupAll, fakeEvents, memoryStorage, registerCleanup } from "../harness.ts"
import { boardTimeout, onBoard, startBoard, startPlugin, startProxy, TOKEN, until, type Proxy } from "./world.ts"

boardTimeout()

afterEach(cleanupAll)

const HOUR = 60 * 60_000

/** The requests of one quiet stretch, by path. */
async function during(proxy: Proxy, ms: number) {
  const start = proxy.requests.length
  await Bun.sleep(ms)
  return proxy.requests.slice(start)
}

describe("polling stays small", () => {
  test("200 finished sessions leave the watcher, after which a round asks nothing", async () => {
    const board = await startBoard()
    const proxy = startProxy(board)
    const skew = { ms: 0 }
    const sessions = Array.from({ length: 200 }, (_, index) => `ses_${index}`)
    const plugin = await startPlugin(proxy, { skew })
    for (const session of sessions) await plugin.call(session, "zboard_inbox", {})
    await Bun.sleep(300)

    // Before they have been idle for an hour: one inbox read each, one task list for all.
    const lists = () => proxy.requests.filter((one) => one.path.startsWith("/tasks?")).length
    const inboxes = () => proxy.requests.filter((one) => one.path.startsWith("/me/inbox/events")).length
    const before = { lists: lists(), inboxes: inboxes() }
    await until("five more rounds", () => inboxes() >= before.inboxes + 1000, 20_000)
    const perRound = (lists() - before.lists) / ((inboxes() - before.inboxes) / 200)

    skew.ms = 2 * HOUR
    await until("everybody has left", async () => (await during(proxy, 200)).length === 0, 20_000)
    const after = await during(proxy, 500)

    console.log(`200 sessions: ${perRound.toFixed(2)} task lists per round, ${after.length} requests in 500 ms after they left`)
    // One list per round, give or take a round cut in half; per session it would be 200.
    expect(perRound).toBeLessThan(2)
    expect(perRound).toBeGreaterThan(0.5)
    expect(after).toEqual([])
  }, 60_000)

  test("a session that left comes back under its name and sees what is unread", async () => {
    const board = await startBoard()
    const proxy = startProxy(board)
    const skew = { ms: 0 }
    const plugin = await startPlugin(proxy, { skew })
    const name = await plugin.nameOf("ses_one")
    skew.ms = 2 * HOUR
    await until("it left", async () => (await during(proxy, 200)).length === 0, 20_000)
    await plugin.call("ses_two", "zboard_post", { hunt: "2026-12-20-Web.test", text: "While you were away", to: [name] })

    const inbox = await plugin.call("ses_one", "zboard_inbox", {})

    expect(inbox).toContain("While you were away")
  }, 30_000)

  test("claims and waits come back after a restart", async () => {
    const board = await startBoard()
    const proxy = startProxy(board)
    const storage = memoryStorage()
    const first = await startPlugin(proxy, { storage })
    const id = await first.create("ses_one")
    await first.task("ses_two", { action: "claim", id })
    await first.call("ses_two", "zboard_tasks", { kind: "audit", wake: true })
    await first.stop()

    const again = await startPlugin(proxy, { storage, project: first.project })
    await again.create("ses_one", { kind: "audit" })
    await again.notice("ses_two", /new ready task/)
    const answer = await again.task("ses_two", { action: "complete", id, note: "after the restart" })

    expect(answer).toContain(`Completed #${id}`)
  })

  test("a subagent leaves as soon as it has stopped, but not while it holds a claim", async () => {
    const board = await startBoard()
    const proxy = startProxy(board)
    const sessions = new Map([["ses_child", { agent: "hunter", parentID: "ses_parent" }]])
    const plugin = await startPlugin(proxy, { sessions })
    const id = await plugin.create("ses_parent")
    await plugin.task("ses_child", { action: "claim", id })
    const child = await plugin.nameOf("ses_child")
    const polled = async () => (await during(proxy, 200)).some((one) => one.profile === child)

    expect(await polled()).toBe(true)
    await plugin.task("ses_child", { action: "complete", id, note: "done" })
    await until("the child left", async () => !(await polled()), 10_000)
  }, 20_000)
})

describe("another front in the same process", () => {
  test("no notice, claim or name crosses between two boards", async () => {
    // Arrange: a second board with lib under another front's keys, as the Agent Board plugin has.
    const hunt = await startBoard()
    const fleet = await startBoard()
    const plugin = await startPlugin(startProxy(hunt))
    const fleetProxy = startProxy(fleet)
    const fleetNotices: string[] = []
    const runs = fakeEvents()
    const other = await startWatcher(
      {
        notify: async (notification) => void fleetNotices.push(`${notification.sessionID}: ${notification.text}`),
        session: async () => ({}),
        runs: () => runs.subscribe() as never,
        clock: systemClock,
        fetch: (url, init) => fetch(url, init),
      },
      {
        runtimeKey: `fazuh.agent-board.runtime.v${RUNTIME_VERSION}`,
        storageKey: "state.v1",
        board: { url: `${fleetProxy.origin}/board/api`, token: () => TOKEN },
        source: "agent-board",
        wording: boardWording({
          label: "Agent Board",
          setup: "",
          tag: "agent-board",
          tools: { read: "board_read", task: "board_task", watch: "board_watch", threads: "board_threads" },
          directory: "agents",
        }),
        newName: () => "quiet-seal",
        introChannel: null,
        colourFor: () => "blue",
        avatars: false,
        mayWake: () => true,
        pollIntervalMs: 20,
        retryMs: 0,
      },
    )
    registerCleanup(() => other.stop())
    other.start()
    const theirs = await other.register("ses_both", async () => ({ channel: "fleet", intro: "", rewrite: false }))
    const ours = await plugin.nameOf("ses_both")

    // Act: the same session is written to and given a task on each board.
    const huntID = await plugin.create("ses_hunt_maker", { for: ours, text: "Hunt work" })
    const { task } = await other.tasks(theirs).create({ channel: "fleet", text: "Fleet work", for: `zubug:user:hunt+quiet-seal` })
    await other.tasks(theirs).claim(task.id, { channel: "fleet", lease: 600 })
    await plugin.task("ses_both", { action: "claim", id: huntID })
    await plugin.notice("ses_both", /Hunt work/)
    await Bun.sleep(150)

    // Assert
    expect(plugin.told("ses_both").some((one) => one.text.includes("Fleet work"))).toBe(false)
    expect(fleetNotices.join("\n")).not.toContain("Hunt work")
    expect(theirs.claims.map((claim) => claim.task)).toEqual([task.id])
    expect(theirs.name).toBe("quiet-seal")
    const fleetNames = (await onBoard(fleet, "/actors")).actors.map((actor: { name: string }) => actor.name)
    const huntNames = (await onBoard(hunt, "/actors")).actors.map((actor: { name: string }) => actor.name)
    expect(fleetNames).not.toContain(ours)
    expect(huntNames).not.toContain("quiet-seal")
  })
})
