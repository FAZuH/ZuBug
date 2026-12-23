// Turning the board on over what was there before, and keeping it from taking the plugin down.
import { afterEach, describe, expect, test } from "bun:test"
import { writeFileSync } from "node:fs"
import { join } from "node:path"
import { cleanupAll, fakeAgentEvents, isolateEnv, memoryStorage, scratchRepo, setupPlugin, type FakeAgentEvents } from "../harness.ts"
import { pausedNames } from "../../src/board/front.ts"
import { STATE_KEY } from "../../src/state.ts"
import { HUNT, startBoard, startPlugin, startProxy, until, type AgentOptions, type Proxy } from "./world.ts"

afterEach(cleanupAll)

const MINUTE = 60_000
const OLD = "hunter/one"

async function world(options: AgentOptions = {}) {
  const board = await startBoard()
  const proxy = startProxy(board)
  const plugin = await startPlugin(proxy, options)
  return { board, proxy, plugin }
}

/** A session saved before the board was turned on. */
function before(project: string, events: { cursor?: number; wakes?: number; notified?: number[] } = {}) {
  return memoryStorage(
    new Map<string, unknown>([
      [
        STATE_KEY,
        {
          sessions: { ses_one: { agent: OLD, project, last_active: Date.now() } },
          agents: { [OLD]: { cursor: null, wakes: 0, notified: [], ...events } },
        },
      ],
    ]),
  )
}

type Saved = { sessions: Record<string, { agent: string }>; agents: Record<string, { wakes: number; notified: number[] }> }

async function upgraded(options: AgentOptions & { events?: boolean } = {}, state: Parameters<typeof before>[1] = {}) {
  const project = scratchRepo()
  const storage = before(project, state)
  const made = await world({ ...options, project, storage })
  const saved = () => storage.data.get(STATE_KEY) as Saved
  return { ...made, saved }
}

/** The events the server holds, by the agent they are addressed to. */
function addressed(proxy: Proxy, queues: Record<string, FakeAgentEvents>) {
  proxy.zb.onTool("poll_events", (args) =>
    queues[String(args.agent)]?.handler(args) ?? { agent: args.agent, events: [], next_cursor: 0, latest_cursor: 0 },
  )
}

/** Events are polled every 5 s. */
const injected = (plugin: Awaited<ReturnType<typeof world>>["plugin"], sessionID: string, pattern: RegExp) =>
  until(`${pattern} to ${sessionID}`, () => plugin.told(sessionID).find((one) => pattern.test(`${one.description}\n${one.text}`)), 12_000)

const named = async (plugin: Awaited<ReturnType<typeof world>>["plugin"]) =>
  (await plugin.callTool("zubug_whoami", "ses_one")).metadata!.agent as string

describe("a board that cannot start", () => {
  test("an unreadable server address leaves the board off and the rest working", async () => {
    const errors: string[] = []
    const plugin = await setupPlugin({
      env: { ZUBUG_BOARD: "1", ZUBUG_SERVER_URL: "not a url" },
      options: { _log: (error: unknown) => errors.push(String(error)) },
    })

    expect([...plugin.tools.keys()]).toEqual(["zubug_whoami"])
    expect((await plugin.callTool("zubug_whoami", "ses_one")).content).toContain("agent:")
    expect(errors.join("\n")).toMatch(/board is off/)
  })

  test("a failure while adding its tools leaves nothing of the board behind", async () => {
    const { proxy, plugin } = await world({ failingTransform: 2 })
    const shared = globalThis as unknown as Record<symbol, unknown>

    expect([...plugin.tools.keys()]).toEqual(["zubug_whoami"])
    expect(plugin.errors.join("\n")).toMatch(/board is off.*transform rejected/)
    for (const key of ["zubug.board.front.v1", "zubug.board.runtime.v2"])
      expect(shared[Symbol.for(`${key}:${proxy.origin}/board/api`)]).toBeUndefined()
  })

  test("its tools are unregistered with the others", async () => {
    const { plugin } = await world()

    await plugin.stop()

    expect(plugin.disposed.filter((name) => name === "tool")).toHaveLength(2)
  })
})

describe("a session saved under its old name", () => {
  test("is never reported under it", async () => {
    const { proxy, plugin } = await upgraded()

    await plugin.context("ses_one")
    const name = await named(plugin)
    await plugin.prompt("ses_one")
    await until("a beat", () => proxy.zb.toolArgs("report_presence").some((args) => args.agent === name))

    expect(proxy.zb.toolArgs("report_presence").map((args) => args.agent)).not.toContain(OLD)
  })

  test("keeps its wake budget and dedupe ring, and the old entry goes", async () => {
    const { proxy, plugin, saved } = await upgraded({ events: true }, { cursor: 3, wakes: 4, notified: [3] })
    addressed(proxy, {})

    await plugin.idle("ses_one")
    const name = await named(plugin)
    await until("the old entry gone", () => !(OLD in saved().agents), 12_000)

    expect(saved().agents[name]).toMatchObject({ wakes: 4, notified: [3] })
    expect(saved().sessions.ses_one!.agent).toBe(name)
  }, 20_000)

  test("gets what was queued for the old name, then stops asking for it", async () => {
    const queue = fakeAgentEvents(OLD)
    queue.append("control", { action: "message", text: "queued before the upgrade" })
    const { proxy, plugin, saved } = await upgraded({ events: true })
    addressed(proxy, { [OLD]: queue })

    await named(plugin)
    await injected(plugin, "ses_one", /queued before the upgrade/)
    await until("the old entry gone", () => !(OLD in saved().agents), 20_000)

    expect(queue.pending()).toEqual([])
  }, 30_000)

  test("stays paused", async () => {
    const queue = fakeAgentEvents(OLD)
    queue.append("control", { action: "pause" })
    const { proxy, plugin } = await upgraded({ events: true })
    addressed(proxy, { [OLD]: queue })
    await injected(plugin, "ses_one", /control: pause/)

    const name = await named(plugin)

    await expect(plugin.executeBefore({ sessionID: "ses_one", tool: "write" })).rejects.toThrow(/paused/)
    expect(pausedNames().has(name)).toBe(true)
    expect(pausedNames().has(OLD)).toBe(false)
    pausedNames().delete(name)
  }, 20_000)

  test("is still usable when the session cannot be read", async () => {
    const { plugin } = await upgraded({ sessionGetFails: true })

    await plugin.prompt("ses_one")

    expect(await named(plugin)).toBe(OLD)
  })
})

describe("while paused", () => {
  async function paused(options: AgentOptions = {}) {
    const made = await world({ ...options, events: true })
    const { proxy, plugin } = made
    const id = await plugin.create("ses_one")
    await plugin.task("ses_two", { action: "claim", id })
    const name = await plugin.nameOf("ses_two")
    const queue = fakeAgentEvents(name)
    queue.append("control", { action: "pause" })
    addressed(proxy, { [name]: queue })
    await injected(plugin, "ses_two", /control: pause/)
    return { ...made, id, name }
  }

  test("wake and follow are refused, reading is not", async () => {
    const { plugin, id, name } = await paused()
    const gate = (tool: string, input: unknown) => plugin.executeBefore({ sessionID: "ses_two", tool, input })

    await gate("zboard_read", { id })
    await gate("zboard_tasks", { kind: "audit" })
    for (const value of [true, false]) {
      await expect(gate("zboard_tasks", { kind: "audit", wake: value })).rejects.toThrow(/paused/)
      await expect(gate("zboard_read", { id, follow: value })).rejects.toThrow(/paused/)
    }
    pausedNames().delete(name)
  }, 20_000)

  test("the claim warning does not offer block", async () => {
    const skew = { ms: 0 }
    const { plugin, name } = await paused({ skew })

    skew.ms = 41 * MINUTE
    const warning = await plugin.notice("ses_two", /is about to end/)

    expect(warning.text).not.toContain("block")
    expect(warning.text).toContain("renew or release")
    pausedNames().delete(name)
  }, 20_000)
})

describe("tidying", () => {
  test("ZUBUG_BOARD from the outer environment does not reach a plain harness", async () => {
    isolateEnv({ ZUBUG_BOARD: "1" })

    const plugin = await setupPlugin({ env: { ZUBUG_SERVER_URL: "http://127.0.0.1:1/mcp" } })

    expect([...plugin.tools.keys()]).toEqual(["zubug_whoami"])
  })

  test("a changed server address is refused before the new server is asked for a hunt", async () => {
    const { board, plugin } = await world()
    await plugin.call("ses_one", "zboard_tasks", {})
    const other = startProxy(board)
    writeFileSync(join(plugin.project, ".opencode/zubug/plugin.json"), JSON.stringify({ url: `${other.origin}/mcp`, token: "new" }))

    await expect(plugin.call("ses_one", "zboard_tasks", { hunt: HUNT })).rejects.toThrow(/restart OpenCode/)

    expect(other.zb.toolCalls("get_record")).toEqual([])
  })

  test("a left task is forgotten once it is no longer left", async () => {
    const { board, proxy, plugin } = await world()
    const id = await plugin.create("ses_maker")
    const label = (change: object) =>
      fetch(`http://board/board/api/messages/${id}/labels`, {
        method: "POST",
        headers: { "x-zubug-role": "agent", "x-board-profile": "somebody", "content-type": "application/json" },
        body: JSON.stringify(change),
        unix: board.unix,
      } as RequestInit)
    const front = () =>
      (globalThis as unknown as Record<symbol, { suspects: Set<string> }>)[
        Symbol.for(`zubug.board.front.v1:${proxy.origin}/board/api`)
      ]!
    await label({ set: { "claimed-by": "somebody", "claimed-at": "2026-12-20T00:00:00Z" } })
    await plugin.notice("ses_maker", /was left/)
    expect(front().suspects.size).toBe(1)

    await label({ unset: ["claimed-by"] })

    await until("forgotten", () => front().suspects.size === 0)
  })
})
