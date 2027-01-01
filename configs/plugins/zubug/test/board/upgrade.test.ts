// Turning the board on over what was there before, and keeping it from taking the plugin down.
import { afterEach, describe, expect, test } from "bun:test"
import { writeFileSync } from "node:fs"
import { join } from "node:path"
import { cleanupAll, memoryStorage, scratchRepo, setupPlugin } from "../harness.ts"
import { STATE_KEY } from "../../src/state.ts"
import { boardTimeout, HUNT, startBoard, startPlugin, startProxy, until, type AgentOptions } from "./world.ts"

boardTimeout()

afterEach(cleanupAll)

const OLD = "hunter/one"

async function world(options: AgentOptions = {}) {
  const board = await startBoard()
  const proxy = startProxy(board)
  const plugin = await startPlugin(proxy, options)
  return { board, proxy, plugin }
}

/** A session saved before the board was turned on. */
function before(project: string) {
  return memoryStorage(
    new Map<string, unknown>([
      [
        STATE_KEY,
        {
          sessions: { ses_one: { agent: OLD, project, last_active: Date.now() } },
        },
      ],
    ]),
  )
}

type Saved = { sessions: Record<string, { agent: string; project: string }> }

async function upgraded(options: AgentOptions = {}) {
  const project = scratchRepo()
  const storage = before(project)
  const made = await world({ ...options, project, storage })
  const saved = () => storage.data.get(STATE_KEY) as Saved
  return { ...made, saved }
}

const named = async (plugin: Awaited<ReturnType<typeof world>>["plugin"]) =>
  (await plugin.callTool("zubug_whoami", "ses_one")).metadata!.agent as string

describe("a board that cannot start", () => {
  test("an unreadable server address leaves the board off and the rest working", async () => {
    const errors: string[] = []
    const plugin = await setupPlugin({
      env: { ZUBUG_SERVER_URL: "not a url" },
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
  test("is renamed to its board name and the old entry goes", async () => {
    const { plugin, saved } = await upgraded()

    const name = await named(plugin)

    expect(name).not.toBe(OLD)
    expect(saved().sessions.ses_one).toMatchObject({ agent: name })
  })

  test("is still usable when the session cannot be read", async () => {
    const { plugin } = await upgraded({ sessionGetFails: true })

    await plugin.prompt("ses_one")

    expect(await named(plugin)).toBe(OLD)
  })
})

describe("tidying", () => {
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
