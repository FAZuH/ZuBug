import { afterEach, expect, test } from "bun:test"
import { cleanupAll, isolateEnv } from "./harness.ts"

afterEach(cleanupAll)

test("cleanupAll unwinds nested env isolation newest first", async () => {
  const original = process.env.ZUBUG_HARNESS_PROBE
  isolateEnv({ ZUBUG_HARNESS_PROBE: "outer" })
  isolateEnv({ ZUBUG_HARNESS_PROBE: "inner" })
  expect(process.env.ZUBUG_HARNESS_PROBE).toBe("inner")
  await cleanupAll()
  expect(process.env.ZUBUG_HARNESS_PROBE).toBe(original)
})
