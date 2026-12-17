import { afterEach, expect, test } from "bun:test"
import { mkdirSync, writeFileSync } from "node:fs"
import { join } from "node:path"
import { sessionAgentName } from "../src/identity.ts"
import { STATE_KEY } from "../src/state.ts"
import { cleanupAll, memoryStorage, scratchDir, scratchRepo, setupPlugin } from "./harness.ts"

afterEach(cleanupAll)

test("setup registers its hooks and the whoami tool; cleanup disposes every registration", async () => {
  const harness = await setupPlugin()
  expect(harness.tools.has("zubug_whoami")).toBe(true)
  await harness.stop()
  expect(harness.disposed.sort()).toEqual([
    "context",
    "experimental.idle",
    "prompt",
    "tool",
    "tool.execute.before",
  ])
})

test("a prompt binds identity from ZB_AGENT_ID and whoami reports it", async () => {
  const harness = await setupPlugin({ env: { ZB_AGENT_ID: "hunter/one" } })
  await harness.prompt("ses_test_a")
  const whoami = await harness.callTool("zubug_whoami", "ses_test_a")
  expect(whoami.content).toContain("agent: hunter/one")
  expect(whoami.metadata).toMatchObject({ agent: "hunter/one" })
})

test("without ZB_AGENT_ID the identity is derived from the session id", async () => {
  const harness = await setupPlugin()
  const whoami = await harness.callTool("zubug_whoami", "ses_test_a")
  expect(whoami.metadata?.agent).toBe(sessionAgentName("ses_test_a"))
  expect(String(whoami.metadata?.agent)).toMatch(/^opencode-[0-9a-f]{8}$/)
})

test("the project key comes from the session directory, not the plugin location", async () => {
  const repo = scratchRepo()
  const elsewhere = scratchDir("location")
  const harness = await setupPlugin({ sessionDirectory: repo, locationDirectory: elsewhere })
  const whoami = await harness.callTool("zubug_whoami", "ses_test_a")
  expect(whoami.metadata?.project).toBe(repo)
  expect(whoami.metadata?.project).not.toBe(elsewhere)
})

test("a failed session lookup falls back to the plugin location", async () => {
  const repo = scratchRepo()
  const harness = await setupPlugin({ sessionDirectory: repo, sessionGetFails: true })
  const whoami = await harness.callTool("zubug_whoami", "ses_test_a")
  expect(whoami.metadata?.project).toBe(repo)
})

test("identity is stable across a restart with the same storage", async () => {
  const repo = scratchRepo()
  const storage = memoryStorage()
  const first = await setupPlugin({ storage, sessionDirectory: repo, env: { ZB_AGENT_ID: "hunter/one" } })
  await first.prompt("ses_test_a")
  await first.stop()

  const second = await setupPlugin({ storage, sessionDirectory: repo, env: { ZB_AGENT_ID: "hunter/two" } })
  const whoami = await second.callTool("zubug_whoami", "ses_test_a")
  expect(whoami.metadata).toMatchObject({ agent: "hunter/one", project: repo })
})

test("state round-trips agent, project, cursor and wake count", async () => {
  const repo = scratchRepo()
  const storage = memoryStorage(
    new Map([
      [STATE_KEY, { sessions: { ses_test_a: { agent: "hunter/one", project: repo, cursor: 42, wakes: 3 } } }],
    ]),
  )
  const harness = await setupPlugin({ storage, sessionDirectory: repo })

  const whoami = await harness.callTool("zubug_whoami", "ses_test_a")
  expect(whoami.metadata).toMatchObject({ agent: "hunter/one", project: repo })

  await harness.prompt("ses_test_a")
  const saved = storage.data.get(STATE_KEY) as
    | {
        sessions: Record<string, { agent: string; project: string; last_active: number }>
        agents: Record<string, { cursor: number | null; wakes: number; notified: number[] }>
      }
    | undefined
  expect(saved?.sessions.ses_test_a).toMatchObject({ agent: "hunter/one", project: repo })
  expect(typeof saved?.sessions.ses_test_a.last_active).toBe("number")
  // The prompt re-armed the agent's wake budget; the cursor survives it.
  expect(saved?.agents["hunter/one"]).toEqual({ cursor: 42, wakes: 0, notified: [] })
})

test("malformed stored sessions are dropped and the rest normalized", async () => {
  const storage = memoryStorage(
    new Map([
      [
        STATE_KEY,
        {
          sessions: {
            ses_bad: { agent: 42 },
            ses_ok: { agent: "hunter/one", project: "/work/repo", cursor: "not-a-number", wakes: -2 },
          },
        },
      ],
    ]),
  )
  const harness = await setupPlugin({ storage })
  const ok = await harness.callTool("zubug_whoami", "ses_ok")
  const bad = await harness.callTool("zubug_whoami", "ses_bad")
  expect(ok.metadata).toMatchObject({ agent: "hunter/one", project: "/work/repo" })
  expect(bad.metadata?.agent).toBe(sessionAgentName("ses_bad"))
})

test("unavailable storage leaves the plugin usable in memory", async () => {
  const harness = await setupPlugin({ storage: memoryStorage(new Map(), { failGet: true, failSet: true }) })
  await harness.prompt("ses_test_a")
  const whoami = await harness.callTool("zubug_whoami", "ses_test_a")
  expect(whoami.metadata?.agent).toBe(sessionAgentName("ses_test_a"))
})

test("whoami shows the configured server and redacts the token", async () => {
  const harness = await setupPlugin({
    env: { ZUBUG_SERVER_URL: "http://zubug.example.test:8787", ZUBUG_TOKEN: "fake-secret-token" },
  })
  const whoami = await harness.callTool("zubug_whoami", "ses_test_a")
  expect(whoami.content).toContain("server: http://zubug.example.test:8787 (env)")
  expect(whoami.content).toContain("token: configured (redacted, env)")
  expect(whoami.content).not.toContain("fake-secret-token")
  expect(JSON.stringify(whoami.metadata)).not.toContain("fake-secret-token")
  expect(whoami.metadata?.token).toBe("redacted")
})

test("whoami reports an unconfigured server and token", async () => {
  const harness = await setupPlugin()
  const whoami = await harness.callTool("zubug_whoami", "ses_test_a")
  expect(whoami.content).toContain("server: not configured")
  expect(whoami.content).toContain("token: not configured")
  expect(whoami.metadata).toMatchObject({ server: null, token: null })
})

test("whoami reads the server URL from the project config", async () => {
  const repo = scratchRepo()
  const configDir = join(repo, ".opencode", "zubug")
  mkdirSync(configDir, { recursive: true })
  writeFileSync(join(configDir, "plugin.json"), JSON.stringify({ url: "http://plugin.example.test:9999" }))
  const harness = await setupPlugin({ sessionDirectory: repo })
  const whoami = await harness.callTool("zubug_whoami", "ses_test_a")
  expect(whoami.content).toContain("server: http://plugin.example.test:9999 (plugin.json)")
})
