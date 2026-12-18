import { afterEach, expect, test } from "bun:test"
import { mkdirSync, writeFileSync } from "node:fs"
import { join } from "node:path"
import { configDir, resolveSecretsFile } from "../../discord-notify.ts"
import { cleanupAll, scratchDir } from "./harness.ts"

afterEach(cleanupAll)

test("configDir follows ZUBUG_CONFIG_DIR, XDG_CONFIG_HOME and HOME precedence", () => {
  expect(
    configDir({
      ZUBUG_CONFIG_DIR: "/custom/config",
      XDG_CONFIG_HOME: "/xdg/config",
      HOME: "/srv/tester",
    }),
  ).toBe("/custom/config")
  expect(
    configDir({
      ZUBUG_CONFIG_DIR: "  ",
      XDG_CONFIG_HOME: "/xdg/config",
      HOME: "/srv/tester",
    }),
  ).toBe(join("/xdg/config", "zubug"))
  expect(
    configDir({
      ZUBUG_CONFIG_DIR: "~/zubug-config",
      HOME: "/srv/tester",
    }),
  ).toBe(join("/srv/tester", "zubug-config"))
  expect(configDir({ HOME: "/srv/tester" })).toBe(join("/srv/tester", ".config", "zubug"))
})

test("configDir reports unset HOME, XDG_CONFIG_HOME and ZUBUG_CONFIG_DIR", () => {
  expect(() => configDir({})).toThrow(/Cannot resolve the ZuBug config directory/)
  expect(() => configDir({ HOME: "  ", XDG_CONFIG_HOME: "", ZUBUG_CONFIG_DIR: "" })).toThrow(
    /HOME, XDG_CONFIG_HOME and ZUBUG_CONFIG_DIR are unset/,
  )
})

test("resolveSecretsFile prefers the explicit override and then the config dir file", async () => {
  const home = scratchDir("discord-home")
  const secretsDir = join(home, ".config", "zubug", "secrets", "discord")
  const secretsFile = join(secretsDir, "notify.key")
  mkdirSync(secretsDir, { recursive: true })
  writeFileSync(secretsFile, "https://discord.com/api/webhooks/1/x\n123\n")

  expect(await resolveSecretsFile({ HOME: home })).toBe(secretsFile)
  expect(
    await resolveSecretsFile({
      HOME: home,
      DISCORD_NOTIFY_SECRETS_FILE: "/override/notify.key",
    }),
  ).toBe("/override/notify.key")
})

test("resolveSecretsFile error names the resolved candidate and the missing config root", async () => {
  const home = scratchDir("discord-empty-home")
  const candidate = join(home, ".config", "zubug", "secrets", "discord", "notify.key")
  await expect(resolveSecretsFile({ HOME: home })).rejects.toThrow(
    new RegExp(`Secrets file not found at ${candidate}`),
  )
  await expect(resolveSecretsFile({})).rejects.toThrow(/Cannot resolve the ZuBug config directory/)
})

test("resolveSecretsFile ignores an adjacent .config/zubug path", async () => {
  const root = scratchDir("discord-adjacent")
  const home = join(root, "home")
  mkdirSync(home, { recursive: true })
  const adjacent = join(root, ".config", "zubug", "secrets", "discord")
  mkdirSync(adjacent, { recursive: true })
  writeFileSync(join(adjacent, "notify.key"), "https://discord.com/api/webhooks/1/x\n123\n")
  const candidate = join(home, ".config", "zubug", "secrets", "discord", "notify.key")
  await expect(resolveSecretsFile({ HOME: home })).rejects.toThrow(
    new RegExp(`Secrets file not found at ${candidate}`),
  )
  const xdgCandidate = join(root, "zubug", "secrets", "discord", "notify.key")
  await expect(resolveSecretsFile({ HOME: home, XDG_CONFIG_HOME: root })).rejects.toThrow(
    new RegExp(`Secrets file not found at ${xdgCandidate}`),
  )
})
