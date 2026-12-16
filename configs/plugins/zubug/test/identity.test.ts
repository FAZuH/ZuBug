import { afterEach, expect, test } from "bun:test"
import { mkdirSync } from "node:fs"
import { hostname } from "node:os"
import { join } from "node:path"
import { canonicalProject, machineName, resolveAgentName, sessionAgentName } from "../src/identity.ts"
import { cleanupAll, commitFile, run, scratchDir, scratchRepo } from "./harness.ts"

afterEach(cleanupAll)

test("ZB_AGENT_ID wins and is trimmed", () => {
  expect(resolveAgentName({ ZB_AGENT_ID: "  hunter/one  " }, "ses_test_a")).toBe("hunter/one")
})

test("a missing or blank ZB_AGENT_ID falls back to the session-derived name", () => {
  expect(resolveAgentName({}, "ses_test_a")).toBe(sessionAgentName("ses_test_a"))
  expect(resolveAgentName({ ZB_AGENT_ID: "   " }, "ses_test_a")).toBe(sessionAgentName("ses_test_a"))
})

test("the machine name prefers a set HOSTNAME and falls back to the kernel host name", () => {
  expect(machineName({ HOSTNAME: "  hunter-box  " })).toBe("hunter-box")
  expect(machineName({ HOSTNAME: "   " })).toBe(hostname())
  expect(machineName({})).toBe(hostname())
})

test("the session-derived name is deterministic, distinct per session and path-free", () => {
  const name = sessionAgentName("ses_test_a")
  expect(name).toBe(sessionAgentName("ses_test_a"))
  expect(name).not.toBe(sessionAgentName("ses_test_b"))
  expect(name).toMatch(/^opencode-[0-9a-f]{8}$/)
})

test("a directory git cannot resolve is used as the project key", () => {
  const missing = join(scratchDir("missing"), "absent")
  expect(canonicalProject(missing)).toBe(missing)
})

test("a git repository subdirectory canonicalizes to the repository root", () => {
  const repo = scratchRepo()
  const sub = join(repo, "nested", "deeper")
  mkdirSync(sub, { recursive: true })
  expect(canonicalProject(sub)).toBe(repo)
})

test("a linked worktree canonicalizes to the main repository", () => {
  const repo = scratchRepo()
  commitFile(repo)
  const worktree = join(scratchDir("worktree"), "wt")
  run("git", ["-C", repo, "worktree", "add", "-q", worktree])
  expect(canonicalProject(worktree)).toBe(repo)
})
