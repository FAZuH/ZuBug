// Agent definitions that can receive a Deadbolt reference carry the rule for
// using it without putting the secret in the conversation.
import { describe, expect, test } from "bun:test"
import { readdirSync, readFileSync } from "node:fs"
import { join } from "node:path"

const agentsDir = join(import.meta.dir, "../../../agents")

const canReceiveReference = (text: string): boolean => {
  const front = text.split("---")[1] ?? ""
  const entries = front.split(/\n(?=\s*- action:)/).map((one) => one.replace(/\s+/g, " ").trim())
  return entries.some(
    (one) =>
      one.includes("action: zubug_needs_you") && one.includes("effect: allow") ||
      (one.includes('action: "*"') && one.includes('resource: "*"') && one.includes("effect: allow")),
  )
}

describe("Deadbolt rule", () => {
  test("every agent that can receive a Deadbolt reference uses deadbolt run or deadbolt ask", () => {
    const files = readdirSync(agentsDir).filter((name) => name.endsWith(".md"))
    const receivers = files.filter((name) => canReceiveReference(readFileSync(join(agentsDir, name), "utf8")))
    expect(receivers.length).toBeGreaterThan(0)
    for (const name of receivers) {
      const text = readFileSync(join(agentsDir, name), "utf8")
      expect(text, name).toContain("deadbolt run")
      expect(text, name).toContain("deadbolt ask")
    }
  })
})
