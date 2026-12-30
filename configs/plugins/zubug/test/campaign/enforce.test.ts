// Slots, stops and what survives a restart or a lost server.
import { afterEach, describe, expect, test } from "bun:test"
import { spawn } from "node:child_process"
import { existsSync, readFileSync } from "node:fs"
import { join } from "node:path"
import { cleanupAll, flush, memoryStorage, registerCleanup, scratchDir } from "../harness.ts"
import { CAMPAIGN, fakeCampaignServer, startCampaign } from "./fake.ts"

afterEach(cleanupAll)

/** A background shell as OpenCode runs it: its own process group. */
function backgroundShell() {
  const child = spawn("sleep", ["30"], { detached: true, stdio: "ignore" })
  const ended = new Promise<NodeJS.Signals | null>((resolve) => child.once("exit", (_code, signal) => resolve(signal)))
  registerCleanup(() => void child.kill("SIGKILL"))
  return { pid: child.pid!, ended }
}

/** A group leader that exits on SIGTERM while its child ignores SIGTERM. */
function stubbornShell() {
  const dir = scratchDir("stubborn")
  const pidfile = join(dir, "child.pid")
  const script = `trap 'exit 0' TERM; (trap '' TERM; sleep 30) & echo $! > '${pidfile}'; wait`
  const leader = spawn("bash", ["-c", script], { detached: true, stdio: "ignore" })
  const leaderEnded = new Promise<void>((resolve) => leader.once("exit", () => resolve()))
  registerCleanup(() => {
    try {
      leader.kill("SIGKILL")
    } catch {}
    try {
      const pid = Number(readFileSync(pidfile, "utf8"))
      process.kill(-pid, "SIGKILL")
    } catch {}
  })
  const childPid = async (): Promise<number> => {
    for (let i = 0; i < 100; i++) {
      if (existsSync(pidfile)) {
        const pid = Number(readFileSync(pidfile, "utf8"))
        if (pid > 1) return pid
      }
      await Bun.sleep(10)
    }
    throw new Error("stubborn child did not start")
  }
  const childGone = async (pid: number): Promise<boolean> => {
    try {
      process.kill(pid, 0)
      return false
    } catch {
      return true
    }
  }
  return { pid: leader.pid!, leaderEnded, childPid, childGone }
}
const shellCreated = (id: string, pid: number, sessionID: string) => ({ info: { id, pid, status: "running", metadata: { sessionID, background: true } } })

async function hunting(options: Parameters<typeof startCampaign>[1] = {}) {
  const harness = await startCampaign(fakeCampaignServer(), options)
  const foreman = await harness.foreman()
  await harness.spawn(foreman, "ses_hunter")
  return harness
}

describe("subagent slots", () => {
  test("a counted subagent takes a slot named after the call, and renews it by check-in", async () => {
    const harness = await startCampaign()
    const foreman = await harness.foreman()

    await harness.spawn(foreman, "ses_hunter", "hunter", "call_9")
    await harness.tick()

    expect(harness.server.slotPuts).toEqual([
      { slot: "s-ses_orc-call_9", body: { campaign: "c-3", machine: "hunt-box-1", session: "ses_orc" } },
    ])
    expect(harness.server.last().slots).toEqual(["s-ses_orc-call_9"])
  })

  test.each(["machine_cap", "no_cap", "stopped", "unhealthy"])("a slot refused with %s refuses the subagent with the reason", async (reason) => {
    const harness = await startCampaign()
    const foreman = await harness.foreman()
    harness.server.mode.slot = { granted: false, reason }

    const call = harness.before(foreman, "subagent", { agent: "hunter" })

    await expect(call).rejects.toThrow(reason)
    await harness.tick()
    expect(harness.server.last().slots).toEqual([])
  })

  test("with the server gone nothing new starts", async () => {
    const harness = await startCampaign()
    const foreman = await harness.foreman()
    harness.server.mode.status = "down"

    await expect(harness.before(foreman, "subagent", { agent: "hunter" })).rejects.toThrow("ZuBug campaign")
    await harness.tick()
    await expect(harness.before(foreman, "subagent", { agent: "review-desk" })).rejects.toThrow("unreachable")
  })

  test("a scout run by the coordinator takes a slot, counts and stops with the campaign", async () => {
    const harness = await startCampaign()
    const foreman = await harness.foreman()
    harness.api()!.register("ses_coord", "coordinator")
    await harness.spawn("ses_coord", "ses_scout", "scout")
    await harness.tick()

    expect(harness.server.slotPuts).toEqual([
      { slot: "s-ses_coord-call_ses_scout", body: { campaign: "c-3", machine: "hunt-box-1", session: "ses_coord" } },
    ])
    const listed = harness.server.last().sessions
    expect(listed.find((one) => one.session === "ses_coord")?.counts).toBe(false)
    expect(listed.find((one) => one.session === "ses_scout")).toMatchObject({
      parent: "ses_coord",
      role: "scout",
      counts: true,
    })
    expect(foreman).toBe("ses_orc")

    harness.server.stop({ mode: "force", interrupt: true })
    await harness.tick()

    expect(harness.interrupts).toContain("ses_scout")
    expect(harness.interrupts).not.toContain("ses_coord")
    await expect(harness.context("ses_scout")).rejects.toThrow("stopped")
  })

  test("the review desk takes no slot", async () => {
    const harness = await startCampaign()
    const foreman = await harness.foreman()

    await harness.spawn(foreman, "ses_desk", "review-desk")

    expect(harness.server.slotPuts).toEqual([])
  })

  test("a slot id over 1 KiB refuses the subagent with the reason and sends nothing", async () => {
    const harness = await startCampaign()
    await harness.foreman()

    await expect(harness.before("ses_orc", "subagent", { agent: "hunter" }, "c".repeat(1030))).rejects.toThrow(/slot id.*1 KiB/)
    expect(harness.server.slotPuts).toEqual([])
  })

  test("the slot is freed when the subagent ends", async () => {
    const harness = await hunting()

    await harness.end("ses_hunter")

    expect(harness.server.slotDeletes).toEqual(["s-ses_orc-call_ses_hunter"])
  })

  test("a subagent that waits for its own shell or subagent keeps its slot", async () => {
    const harness = await hunting()
    await harness.event("shell.created", shellCreated("sh_1", 999_999, "ses_hunter"))
    await harness.spawn("ses_hunter", "ses_poc", "poc")
    await harness.end("ses_hunter")
    expect(harness.server.slotDeletes).toEqual([])

    await harness.end("ses_poc")
    await harness.event("shell.exited", { id: "sh_1" })
    await harness.run("ses_hunter")
    await harness.end("ses_hunter")

    expect(harness.server.slotDeletes).toEqual(["s-ses_hunter-call_ses_poc", "s-ses_orc-call_ses_hunter"])
  })

  test("resuming an ended subagent takes a new slot, a follow-up to a running one does not", async () => {
    const harness = await hunting()
    await harness.before("ses_orc", "subagent", { agent: "hunter", sessionID: "ses_hunter" }, "call_steer")
    await harness.end("ses_hunter")

    await harness.before("ses_orc", "subagent", { agent: "hunter", sessionID: "ses_hunter" }, "call_resume")

    expect(harness.server.slotPuts.map((put) => put.slot)).toEqual(["s-ses_orc-call_ses_hunter", "s-ses_orc-call_resume"])
  })

  test("a subagent call that fails frees its slot", async () => {
    const harness = await startCampaign()
    const foreman = await harness.foreman()
    await harness.before(foreman, "subagent", { agent: "nobody" }, "call_9")

    await harness.executeAfter({ sessionID: foreman, tool: "subagent", id: "call_9", status: "error", input: {} })
    await flush()

    expect(harness.server.slotDeletes).toEqual(["s-ses_orc-call_9"])
  })

  test("a slot the server dropped is taken again for a subagent that still runs", async () => {
    const harness = await hunting()
    harness.server.mode.goneSlots = ["s-ses_orc-call_ses_hunter"]

    await harness.tick()

    expect(harness.server.slotPuts.map((put) => put.slot)).toEqual(["s-ses_orc-call_ses_hunter", "s-ses_orc-call_ses_hunter"])
  })
})

describe("while a stop applies", () => {
  test.each(["warn", "soft", "force"])("mode %s: campaign sessions start no subagent and claim nothing", async (mode) => {
    const harness = await hunting()
    harness.server.stop({ mode, interrupt: mode === "force" })
    await harness.tick()

    await expect(harness.before("ses_orc", "subagent", { agent: "hunter" })).rejects.toThrow("tokens")
    await expect(harness.before("ses_orc", "zboard_task", { action: "claim", kind: "poc" })).rejects.toThrow("tokens")
    await harness.before("ses_orc", "zboard_task", { action: "release", id: "4", note: "x" })
    await harness.before("ses_orc", "shell", { command: "ls" })
    await harness.before("ses_mine", "subagent", { agent: "hunter" })
  })

  test("soft: running sessions are left to finish", async () => {
    const harness = await hunting()
    harness.server.stop({ mode: "soft" })

    await harness.tick()

    await harness.context("ses_hunter")
    expect(harness.interrupts).toEqual([])
    expect(harness.told("ses_hunter")).toEqual([])
  })

  test("warn: running counted sessions are told to wrap up, again after a while, and nobody else", async () => {
    const harness = await hunting()
    await harness.spawn("ses_orc", "ses_idle")
    await harness.end("ses_idle")
    await harness.run("ses_orc")
    harness.server.stop({ mode: "warn" })

    await harness.tick()
    await harness.tick()
    harness.clock.now += 61_000
    await harness.tick()

    expect(harness.told("ses_hunter")).toHaveLength(2)
    expect(harness.told("ses_hunter")[0]).toMatchObject({ resume: false, text: expect.stringContaining("zboard_task") })
    expect([...harness.told("ses_idle"), ...harness.told("ses_orc")]).toEqual([])
    expect(harness.interrupts).toEqual([])
  })

  test("interrupt: counted sessions are latched, interrupted and their background shells killed", async () => {
    const harness = await hunting()
    const shell = backgroundShell()
    await harness.event("shell.created", shellCreated("sh_1", shell.pid, "ses_hunter"))
    harness.server.stop({ mode: "force", interrupt: true })

    await harness.tick()

    expect(harness.interrupts).toEqual(["ses_hunter"])
    expect(await shell.ended).toBe("SIGTERM")
    await expect(harness.context("ses_hunter")).rejects.toThrow("stopped")
    await harness.context("ses_orc")
    expect(harness.server.slotDeletes).toEqual(["s-ses_orc-call_ses_hunter"])
  })

  test("interrupt: every counted session is latched before the first one is interrupted", async () => {
    const turns: string[] = []
    let harness: Awaited<ReturnType<typeof hunting>>
    // Stopping one session can wake another, which must already be refused.
    harness = await hunting({
      onInterrupt: async (sessionID) => {
        const other = sessionID === "ses_hunter" ? "ses_poc" : "ses_hunter"
        await harness.context(other).then(
          () => turns.push(`${other} ran`),
          () => turns.push(`${other} refused`),
        )
      },
    })
    await harness.spawn("ses_hunter", "ses_poc", "poc")
    harness.server.stop({ mode: "force", interrupt: true })

    await harness.tick()

    expect(turns).toEqual(["ses_poc refused", "ses_hunter refused"])
  })

  test("interrupt: a shell of an ordinary session is left alone", async () => {
    const harness = await hunting()
    const shell = backgroundShell()
    await harness.event("shell.created", shellCreated("sh_1", shell.pid, "ses_mine"))
    harness.server.stop({ mode: "force", interrupt: true })

    await harness.tick()

    expect(await Promise.race([shell.ended, Bun.sleep(200).then(() => "running")])).toBe("running")
  })

  test("interrupt: a session found after the stop began is latched from its first turn", async () => {
    const harness = await hunting()
    harness.server.stop({ mode: "force", interrupt: true })
    await harness.tick()
    harness.sessions.set("ses_late", { parentID: "ses_hunter", agent: "poc" })

    await expect(harness.context("ses_late")).rejects.toThrow("stopped")
  })

  test("interrupt: a session stays latched while any stop is left", async () => {
    const harness = await hunting()
    harness.server.stop({ mode: "force", interrupt: true })
    await harness.tick()
    harness.server.stop({ mode: "soft" })

    await harness.tick()

    await expect(harness.context("ses_hunter")).rejects.toThrow("stopped")
  })

  test("interrupt: a restart keeps the stop before the server is heard again", async () => {
    const storage = memoryStorage()
    const harness = await hunting({ storage })
    harness.server.stop({ mode: "force", interrupt: true })
    await harness.tick()
    await harness.stop()
    harness.server.mode.status = "down"

    const again = await startCampaign(harness.server, { storage, project: harness.project, sessions: harness.sessions })

    await expect(again.context("ses_hunter")).rejects.toThrow("stopped")
    await expect(again.before("ses_orc", "subagent", { agent: "hunter" })).rejects.toThrow("tokens")
  })

  test("lifted: the latch goes and the foreman is told to continue", async () => {
    const harness = await hunting()
    harness.server.stop({ mode: "force", interrupt: true })
    await harness.tick()
    harness.server.mode.stop = null

    await harness.tick()

    await harness.context("ses_hunter")
    await harness.before("ses_orc", "subagent", { agent: "hunter" })
    expect(harness.told("ses_orc")).toEqual([expect.objectContaining({ resume: true, text: expect.stringContaining("Continue") })])
    await harness.tick()
    expect(harness.told("ses_orc")).toHaveLength(1)
  })
})

describe("campaign over", () => {
  test("when the campaign has ended, its counted sessions stay stopped and its foreman starts nothing", async () => {
    const harness = await hunting()
    harness.server.mode.campaign = null

    await harness.tick()

    expect(harness.interrupts).toEqual(["ses_hunter"])
    await expect(harness.context("ses_hunter")).rejects.toThrow("stopped")
    await harness.context("ses_orc")
    await expect(harness.before("ses_orc", "subagent", { agent: "hunter" })).rejects.toThrow("ZuBug campaign")
    await harness.tick()
    expect(harness.server.last().sessions).toEqual([])
    expect(harness.told("ses_orc")).toEqual([])
  })

  test("when the campaign is replaced, its sessions follow the new one", async () => {
    const harness = await hunting()
    harness.server.mode.campaign = { ...CAMPAIGN, id: "c-4", task_label: "campaign=c-4" }

    await harness.tick()
    await harness.tick()

    await harness.context("ses_hunter")
    await harness.before("ses_orc", "subagent", { agent: "hunter" })
    expect(harness.interrupts).toEqual([])
    expect(harness.server.last().sessions.map((one) => one.session)).toEqual(["ses_orc", "ses_hunter"])
  })

  test("a foreman of a campaign that is not running starts nothing", async () => {
    const harness = await startCampaign()
    const foreman = await harness.foreman()
    harness.server.mode.campaign = { ...CAMPAIGN, status: "stopped" }

    await harness.tick()

    await expect(harness.before(foreman, "subagent", { agent: "hunter" })).rejects.toThrow("not running")
  })
})

describe("sessions by other tools", () => {
  test.each(["opencode_session_create", "opencode_session_prompt", "automation_create", "automation_update", "automation_resume"])(
    "campaign sessions cannot use %s, others can",
    async (tool) => {
      const harness = await hunting()

      await expect(harness.before("ses_hunter", tool)).rejects.toThrow("subagent")
      await harness.before("ses_mine", tool)
    },
  )
})

describe("restart", () => {
  test("persisted limits apply before the first check-in, including time passed while down", async () => {
    const server = fakeCampaignServer()
    const storage = memoryStorage()
    const clock = { now: Date.parse("2026-01-05T12:00:00Z") }
    server.mode.limits = [{ scope: "fleet", budget: "time_seconds", limit: 100, used: 10, mode: "force" }]
    const first = await startCampaign(server, { storage, seams: { now: () => clock.now } })
    const foreman = await first.foreman()
    await first.spawn(foreman, "ses_hunter")
    await first.stop()
    server.mode.status = "down"
    clock.now += 200_000

    const again = await startCampaign(server, { storage, project: first.project, sessions: first.sessions, seams: { now: () => clock.now } })

    await expect(again.context("ses_hunter")).rejects.toThrow("stopped")
  })

  test("nothing new starts before the first check-in succeeds after a restart", async () => {
    const server = fakeCampaignServer()
    const storage = memoryStorage()
    const first = await startCampaign(server, { storage })
    await first.foreman()
    await first.stop()

    const again = await startCampaign(server, { storage, project: first.project, sessions: first.sessions })

    await expect(again.before("ses_orc", "subagent", { agent: "hunter" })).rejects.toThrow("unreachable")
    await again.tick()
    await again.before("ses_orc", "subagent", { agent: "hunter" })
  })
})

describe("a readiness blip", () => {
  test("the same campaign returning leaves its sessions working", async () => {
    const harness = await hunting()
    harness.server.mode.campaign = { ...CAMPAIGN, assignment: null }
    await harness.tick()

    harness.server.mode.campaign = CAMPAIGN
    await harness.tick()

    await harness.context("ses_hunter")
    await harness.before("ses_orc", "subagent", { agent: "hunter" })
  })

  test.each(["model", "contextWatch"] as const)("an unhealthy joined answer (%s probe failed) keeps sessions working but starts nothing new", async (probe) => {
    const harness = await hunting()
    const shell = backgroundShell()
    await harness.event("shell.created", shellCreated("sh_1", shell.pid, "ses_hunter"))
    harness.readiness[probe] = false
    harness.server.mode.campaign = { ...CAMPAIGN, assignment: null }

    await harness.tick()

    expect(harness.server.last().ready).toMatchObject(probe === "model" ? { model: false } : { context_watch: false })
    expect(harness.interrupts).toEqual([])
    expect(await Promise.race([shell.ended, Bun.sleep(200).then(() => "running")])).toBe("running")
    await harness.context("ses_hunter")
    await expect(harness.before("ses_orc", "subagent", { agent: "hunter" })).rejects.toThrow("no assignment")
    await expect(harness.before("ses_orc", "zboard_task", { action: "claim", kind: "poc" })).rejects.toThrow("no assignment")

    harness.readiness[probe] = true
    harness.server.mode.campaign = CAMPAIGN
    await harness.tick()

    await harness.context("ses_hunter")
    await harness.before("ses_orc", "subagent", { agent: "hunter" })
  })

  test("a null campaign ends its sessions even when the machine reported not ready", async () => {
    const harness = await hunting()
    harness.readiness.model = false
    harness.server.mode.campaign = null

    await harness.tick()

    expect(harness.interrupts).toContain("ses_hunter")
    await expect(harness.context("ses_hunter")).rejects.toThrow("stopped")
    await expect(harness.before("ses_orc", "subagent", { agent: "hunter" })).rejects.toThrow("ZuBug campaign")
  })

  test("an unhealthy joined answer still applies its force stop, limits and grace", async () => {
    const harness = await hunting()
    const shell = backgroundShell()
    await harness.event("shell.created", shellCreated("sh_1", shell.pid, "ses_hunter"))
    harness.readiness.model = false
    harness.server.mode.campaign = { ...CAMPAIGN, assignment: null }
    harness.server.stop({ mode: "force", interrupt: true })

    await harness.tick()

    expect(harness.interrupts).toContain("ses_hunter")
    expect(await shell.ended).toBe("SIGTERM")
    await expect(harness.context("ses_hunter")).rejects.toThrow("stopped")

    const limits = await hunting()
    limits.server.mode.campaign = { ...CAMPAIGN, assignment: null }
    limits.server.mode.limits = [{ scope: "fleet", budget: "time_seconds", limit: 100, used: 99, mode: "force" }]
    await limits.tick()
    limits.server.mode.status = "down"
    limits.clock.now += 2_000
    await limits.tick()
    expect(limits.interrupts).toContain("ses_hunter")

    const grace = await hunting()
    grace.server.mode.campaign = { ...CAMPAIGN, assignment: null }
    grace.server.mode.limits = [{ scope: "fleet", budget: "time_seconds", limit: 100, used: 99, mode: "warn" }]
    grace.server.mode.warnGrace = { percent: 120, seconds: 5 }
    await grace.tick()
    grace.server.mode.status = "down"
    grace.clock.now += 2_000
    await grace.tick()
    await expect(grace.before("ses_orc", "subagent", { agent: "hunter" })).rejects.toThrow("a stop applies")
    grace.clock.now += 6_000
    await grace.tick()
    expect(grace.interrupts).toContain("ses_hunter")
    await expect(grace.context("ses_hunter")).rejects.toThrow("stopped")
  })

  test("a slot freed on an unhealthy machine is kept and taken again when healthy", async () => {
    const harness = await hunting()
    const slot = "s-ses_orc-call_ses_hunter"
    harness.server.mode.campaign = { ...CAMPAIGN, assignment: null }
    harness.server.mode.slot = { granted: false, reason: "unhealthy" }
    harness.server.mode.goneSlots = [slot]

    await harness.tick()
    await harness.tick()

    expect(harness.server.slotPuts.filter((put) => put.slot === slot).length).toBeGreaterThanOrEqual(2)
    expect(harness.server.last().slots).toContain(slot)
    await harness.context("ses_hunter")

    harness.server.mode.campaign = CAMPAIGN
    harness.server.mode.slot = { granted: true }
    const attempts = harness.server.slotPuts.filter((put) => put.slot === slot).length
    await harness.tick()

    expect(harness.server.slotPuts.filter((put) => put.slot === slot).length).toBeGreaterThan(attempts)
    expect(harness.server.last().slots).toContain(slot)
    harness.server.mode.goneSlots = []
    await harness.tick()
    expect(harness.server.last().slots).toContain(slot)
  })
})

describe("shells", () => {
  test("the SIGKILL still reaches the group after its leader exited on SIGTERM", async () => {
    const harness = await hunting()
    const shell = stubbornShell()
    const child = await shell.childPid()
    await harness.event("shell.created", shellCreated("sh_1", shell.pid, "ses_hunter"))
    harness.server.stop({ mode: "force", interrupt: true })

    await harness.tick()
    await shell.leaderEnded
    await harness.event("shell.exited", { id: "sh_1" })
    await Bun.sleep(3_400)

    expect(await shell.childGone(child)).toBe(true)
  })
})

describe("server unreachable", () => {
  test.each([
    ["time", { scope: "fleet", budget: "time_seconds", limit: 100, used: 90, mode: "force" }, 11_000, undefined],
    ["token", { scope: "machine", budget: "tokens", limit: 1000, used: 900, mode: "force" }, 0, { input: 150 }],
  ])("the %s budget is kept from the last limits", async (_name, limit, passed, tokens) => {
    const harness = await hunting()
    harness.server.mode.limits = [limit]
    await harness.tick()
    harness.server.mode.status = "down"
    harness.clock.now += passed
    harness.sessions.get("ses_hunter")!.tokens = tokens

    await harness.tick()

    expect(harness.interrupts).toEqual(["ses_hunter"])
    await expect(harness.context("ses_hunter")).rejects.toThrow("stopped")
  })

  test("under the limit, running work carries on", async () => {
    const harness = await hunting()
    harness.server.mode.limits = [{ scope: "fleet", budget: "time_seconds", limit: 100, used: 10, mode: "force" }]
    await harness.tick()
    harness.server.mode.status = "down"
    harness.clock.now += 30_000

    await harness.tick()

    await harness.context("ses_hunter")
    expect(harness.interrupts).toEqual([])
  })

  test("a warn budget interrupts after the grace time", async () => {
    const harness = await hunting()
    harness.server.mode.limits = [{ scope: "fleet", budget: "time_seconds", limit: 100, used: 99, mode: "warn" }]
    harness.server.mode.warnGrace = { percent: 1000, seconds: 60 }
    await harness.tick()
    harness.server.mode.status = "down"
    harness.clock.now += 2_000
    await harness.tick()
    const warned = harness.told("ses_hunter").length

    harness.clock.now += 61_000
    await harness.tick()

    expect(warned).toBe(1)
    expect(harness.interrupts).toEqual(["ses_hunter"])
  })
})
