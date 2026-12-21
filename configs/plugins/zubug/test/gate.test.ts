import { afterEach, expect, jest, test } from "bun:test"
import { cleanupAll, fakeAgentEvents, fakeMcp, flush, memoryStorage, setupPlugin } from "./harness.ts"
import { STATE_KEY } from "../src/state.ts"

afterEach(async () => {
  await cleanupAll()
  jest.useRealTimers()
})

const SERVER_ENV = {
  ZB_AGENT_ID: "hunter/one",
  ZUBUG_SERVER_URL: "http://zubug.example.test:8787",
  ZUBUG_TOKEN: "test-token",
  HOSTNAME: "test-machine",
}

const POLL_MS = 5_000

async function setup(storage = memoryStorage()) {
  jest.useFakeTimers()
  const mcp = fakeMcp()
  const channel = fakeAgentEvents()
  mcp.onTool("poll_events", channel.handler)
  const harness = await setupPlugin({
    storage,
    env: SERVER_ENV,
    events: true,
    options: { _mcpFetch: mcp.fetch, _log: () => {} },
  })
  await harness.prompt("ses_test_a")
  await flush()
  return { harness, mcp, channel }
}

// Advance the faked clock and let the sweep's promise chain settle.
async function sweep(ms = POLL_MS): Promise<void> {
  jest.advanceTimersByTime(ms)
  await flush()
}

// What a paused agent may still call. The host names an MCP tool
// `zb-<server id>_<tool>` in a tool call and `zb-<server id>.<tool>` in Code
// Mode, a permission rule may spell it `zb_<tool>`: all normalize to the same
// bare tool name. Read-only built-ins, whoami, the claim's heartbeat, the store
// path and the server's read-only tools; then the same for the tool names of a
// server from before the toolsets.
const ALLOWED_WHILE_PAUSED = [
  "read",
  "grep",
  "glob",
  "list",
  "webfetch",
  "zubug_whoami",
  "zb-86d53d1e_heartbeat_lane",
  "zb-86d53d1e_get_record",
  "zb-86d53d1e_search_records",
  "zb-86d53d1e_check_finding",
  "zb-86d53d1e_get_path",
  "zb-86d53d1e.heartbeat_lane",
  "zb-86d53d1e.list_findings",
  "zb-86d53d1e.read_artifact",
  "zb_heartbeat_lane",
  "zb_get_record",
  "zb-86d53d1e.lane_heartbeat",
  "zb-86d53d1e.finding_list",
  "zb-86d53d1e.lane_show",
  "zb-86d53d1e.finding_search",
  "zb-86d53d1e.path",
  "zb-86d53d1e.wiki_status",
  "zb-86d53d1e.status",
  "zb_lane_heartbeat",
  "zb_finding_list",
  "zb_path",
  "zb.finding_list",
]

// Mutating tools, and the two the plugin calls itself: report_presence is a
// presence write and poll_events could ack the resume control. run_gate records
// a verdict on the program despite reading like a check. todowrite is not
// read-only.
const REFUSED_WHILE_PAUSED = [
  "write",
  "edit",
  "bash",
  "shell",
  "patch",
  "todowrite",
  "zb-86d53d1e_claim_lane",
  "zb-86d53d1e_release_lane",
  "zb-86d53d1e_copy_lane_files",
  "zb-86d53d1e_add_ledger_entry",
  "zb-86d53d1e_create_finding",
  "zb-86d53d1e_update_finding",
  "zb-86d53d1e_add_hunt",
  "zb-86d53d1e_run_gate",
  "zb-86d53d1e_report_presence",
  "zb-86d53d1e_poll_events",
  "zb-86d53d1e.report_presence",
  "zb_claim_lane",
  // Another MCP server's read-shaped tool is not a zb read.
  "github-ro_get_record",
  "zbx_get_record",
  "github-ro.finding_list",
  "other-server.set_status",
  "zb-86d53d1e.lane_claim",
  "zb-86d53d1e.lane_release",
  "zb-86d53d1e.lane_submit",
  "zb-86d53d1e.ledger_add",
  "zb-86d53d1e.finding_new",
  "zb-86d53d1e.finding_set",
  "zb-86d53d1e.hunt_add",
  "zb-86d53d1e.gate_check",
  "zb-86d53d1e.agent_status",
  "zb-86d53d1e.agent_events",
  "zb_lane_claim",
  "zb_agent_status",
]

test.each(ALLOWED_WHILE_PAUSED)("a paused agent may still call %s", async (tool) => {
  const { harness, channel } = await setup()
  channel.append("control", { action: "pause" })
  await sweep()

  await expect(harness.executeBefore({ sessionID: "ses_test_a", tool })).resolves.toBeUndefined()
})

test.each(REFUSED_WHILE_PAUSED)("a paused agent is refused %s", async (tool) => {
  const { harness, channel } = await setup()
  channel.append("control", { action: "pause" })
  await sweep()

  await expect(harness.executeBefore({ sessionID: "ses_test_a", tool, input: {} })).rejects.toThrow(/paused/)
})

test("the refusal names the paused state, the tool and the resume path", async () => {
  const { harness, channel } = await setup()
  channel.append("control", { action: "pause" })
  await sweep()

  const error = await harness
    .executeBefore({ sessionID: "ses_test_a", tool: "bash", input: { command: "ls" } })
    .then(
      () => undefined,
      (reason: unknown) => reason,
    )
  expect(error).toBeInstanceOf(Error)
  const message = error instanceof Error ? error.message : ""
  expect(message).toContain("paused")
  expect(message).toContain("bash")
  expect(message).toContain("ZuBug web panel")
  expect(message).toMatch(/read-only/i)
})

test("resume lifts the gate", async () => {
  const { harness, channel } = await setup()
  channel.append("control", { action: "pause" })
  await sweep()
  await expect(harness.executeBefore({ sessionID: "ses_test_a", tool: "edit" })).rejects.toThrow()

  channel.append("control", { action: "resume" })
  await sweep()
  await expect(harness.executeBefore({ sessionID: "ses_test_a", tool: "edit" })).resolves.toBeUndefined()
})

test("a resume is injected and opens the gate even with the wake budget spent", async () => {
  const { harness, channel } = await setup()
  channel.append("control", { action: "pause" })
  await sweep()
  Array.from({ length: 9 }, (_, i) => channel.append("control", { action: "message", message: `notice ${i}` }))
  await sweep()
  // The budget is spent (10 wakes): this message is left unacked, the resume
  // behind it is still injected - otherwise the gate could stay closed forever.
  channel.append("control", { action: "message", message: "blocked" })
  channel.append("control", { action: "resume" })
  await sweep()

  expect(harness.syntheticCalls.length).toBe(11)
  expect(String(harness.syntheticCalls.at(-1)?.text)).toContain('action="resume"')
  await expect(harness.executeBefore({ sessionID: "ses_test_a", tool: "bash" })).resolves.toBeUndefined()
})

test("a stop control does not gate tools", async () => {
  const { harness, channel } = await setup()
  channel.append("control", { action: "stop" })
  await sweep()

  await expect(harness.executeBefore({ sessionID: "ses_test_a", tool: "bash" })).resolves.toBeUndefined()
})

test("an unbound session is allowed", async () => {
  const { harness, channel } = await setup()
  channel.append("control", { action: "pause" })
  await sweep()

  await expect(harness.executeBefore({ sessionID: "ses_unknown", tool: "bash" })).resolves.toBeUndefined()
})

test("a restart starts unpaused: the paused set is not persisted", async () => {
  const storage = memoryStorage()
  jest.useFakeTimers()
  const mcp = fakeMcp()
  const channel = fakeAgentEvents()
  mcp.onTool("poll_events", channel.handler)
  const first = await setupPlugin({
    storage,
    env: SERVER_ENV,
    events: true,
    options: { _mcpFetch: mcp.fetch, _log: () => {} },
  })
  await first.prompt("ses_test_a")
  await flush()
  channel.append("control", { action: "pause" })
  await sweep()
  await expect(first.executeBefore({ sessionID: "ses_test_a", tool: "bash" })).rejects.toThrow()

  await first.stop()
  const second = await setupPlugin({ storage, env: SERVER_ENV })
  await expect(second.executeBefore({ sessionID: "ses_test_a", tool: "bash" })).resolves.toBeUndefined()
})

test("a pause for one agent leaves another agent's session alone", async () => {
  jest.useFakeTimers()
  const now = Date.now()
  const storage = memoryStorage(
    new Map([
      [
        STATE_KEY,
        {
          sessions: {
            ses_test_a: { agent: "hunter/one", project: "/work/repo", last_active: now },
            ses_other: { agent: "hunter/two", project: "/work/repo", last_active: now },
          },
          agents: { "hunter/one": { cursor: null, wakes: 0, notified: [] } },
        },
      ],
    ]),
  )
  const mcp = fakeMcp()
  const channel = fakeAgentEvents()
  mcp.onTool("poll_events", channel.handler)
  const harness = await setupPlugin({
    storage,
    env: SERVER_ENV,
    events: true,
    options: { _mcpFetch: mcp.fetch, _log: () => {} },
  })
  channel.append("control", { action: "pause" })
  await sweep()

  await expect(harness.executeBefore({ sessionID: "ses_test_a", tool: "bash" })).rejects.toThrow()
  await expect(harness.executeBefore({ sessionID: "ses_other", tool: "bash" })).resolves.toBeUndefined()
})

test("a stale pause is pruned with its agent and does not gate a rebind", async () => {
  jest.useFakeTimers()
  const now = Date.now()
  const storage = memoryStorage(
    new Map([
      [
        STATE_KEY,
        {
          sessions: {
            ses_old: {
              agent: "hunter/one",
              project: "/work/repo",
              last_active: now - 8 * 24 * 60 * 60 * 1000,
            },
          },
          agents: { "hunter/one": { cursor: null, wakes: 0, notified: [] } },
        },
      ],
    ]),
  )
  const mcp = fakeMcp()
  const channel = fakeAgentEvents()
  mcp.onTool("poll_events", channel.handler)
  const harness = await setupPlugin({
    storage,
    env: SERVER_ENV,
    events: true,
    options: { _mcpFetch: mcp.fetch, _log: () => {} },
  })
  // The pause lands on the stale session, then the prune drops the agent.
  channel.append("control", { action: "pause" })
  await sweep()

  await harness.prompt("ses_new")
  await flush()
  await expect(harness.executeBefore({ sessionID: "ses_new", tool: "bash" })).resolves.toBeUndefined()
})

test("setup without the execute.before hook keeps presence and polling, gate off", async () => {
  jest.useFakeTimers()
  const logs: string[] = []
  const mcp = fakeMcp()
  const channel = fakeAgentEvents()
  mcp.onTool("poll_events", channel.handler)
  const harness = await setupPlugin({
    env: SERVER_ENV,
    events: true,
    toolHookMissing: true,
    options: {
      _mcpFetch: mcp.fetch,
      _log: (error: unknown) => logs.push(error instanceof Error ? error.message : String(error)),
    },
  })
  await harness.prompt("ses_test_a")
  await flush()
  channel.append("control", { action: "pause" })
  await sweep()

  expect(harness.syntheticCalls.length).toBe(1)
  expect(mcp.toolArgs("report_presence").at(-1)).toMatchObject({ state: "paused" })
  expect(logs.filter((line) => line.includes("execute.before")).length).toBe(1)
})
