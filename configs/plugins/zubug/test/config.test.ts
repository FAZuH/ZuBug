import { afterEach, expect, test } from "bun:test"
import { mkdirSync, writeFileSync } from "node:fs"
import { join } from "node:path"
import { discoverConnection } from "../src/config.ts"
import { cleanupAll, scratchDir } from "./harness.ts"

afterEach(cleanupAll)

function projectFixture(): { dir: string; configDir: string } {
  const dir = scratchDir("config")
  const configDir = join(dir, ".opencode", "zubug")
  mkdirSync(configDir, { recursive: true })
  return { dir, configDir }
}

function writePluginJson(configDir: string, value: unknown): void {
  writeFileSync(join(configDir, "plugin.json"), JSON.stringify(value))
}

function writeConfigEnv(configDir: string, value: string): void {
  writeFileSync(join(configDir, "config.env"), value)
}

test("nothing configured yields no server URL and no token", () => {
  const { dir } = projectFixture()
  expect(discoverConnection({ projectDir: dir, env: {} })).toEqual({})
})

test("ZUBUG_PROJECT_CONFIG_DIR replaces the default project config dir for files and token", () => {
  const { dir, configDir } = projectFixture()
  writePluginJson(configDir, { url: "http://default.example.test:1", token: "default-token" })
  const overrideDir = join(dir, "custom-zubug")
  mkdirSync(overrideDir, { recursive: true })
  writePluginJson(overrideDir, { url: "http://override.example.test:2" })
  writeFileSync(join(overrideDir, "token"), "override-file-token\n")
  const config = discoverConnection({
    projectDir: dir,
    env: { ZUBUG_PROJECT_CONFIG_DIR: overrideDir },
  })
  expect(config.url).toBe("http://override.example.test:2")
  expect(config.token).toBe("override-file-token")
  expect(config.tokenFile).toBe(join(overrideDir, "token"))
})

test("a relative ZUBUG_PROJECT_CONFIG_DIR resolves under the project directory", () => {
  const { dir } = projectFixture()
  const overrideDir = join(dir, "relocated", "zubug")
  mkdirSync(overrideDir, { recursive: true })
  writeConfigEnv(overrideDir, "ZUBUG_SERVER_URL=http://relative.example.test:3\n")
  const config = discoverConnection({
    projectDir: dir,
    env: { ZUBUG_PROJECT_CONFIG_DIR: join("relocated", "zubug") },
  })
  expect(config.url).toBe("http://relative.example.test:3")
})

test("empty ZUBUG_PROJECT_CONFIG_DIR falls back to the default project config dir", () => {
  const { dir, configDir } = projectFixture()
  writeConfigEnv(configDir, "ZUBUG_SERVER_URL=http://default.example.test:4\n")
  const config = discoverConnection({
    projectDir: dir,
    env: { ZUBUG_PROJECT_CONFIG_DIR: "   " },
  })
  expect(config.url).toBe("http://default.example.test:4")
})

test("tilde ZUBUG_PROJECT_CONFIG_DIR expands with HOME", () => {
  const { dir } = projectFixture()
  const homeDir = join(dir, "fake-home")
  const overrideDir = join(homeDir, "zubug-config")
  mkdirSync(overrideDir, { recursive: true })
  writeConfigEnv(overrideDir, "ZUBUG_SERVER_URL=http://tilde.example.test:5\n")
  const config = discoverConnection({
    projectDir: dir,
    env: { ZUBUG_PROJECT_CONFIG_DIR: "~/zubug-config", HOME: homeDir },
  })
  expect(config.url).toBe("http://tilde.example.test:5")
})

test("env server URL wins over plugin.json and config.env", () => {
  const { dir, configDir } = projectFixture()
  writePluginJson(configDir, { url: "http://plugin.example.test:1" })
  writeConfigEnv(configDir, "ZUBUG_SERVER_URL=http://config-env.example.test:2\n")
  const config = discoverConnection({
    projectDir: dir,
    env: { ZUBUG_SERVER_URL: "http://env.example.test:3" },
  })
  expect(config.url).toBe("http://env.example.test:3")
  expect(config.urlSource).toBe("env")
})

test("plugin.json server URL wins over config.env", () => {
  const { dir, configDir } = projectFixture()
  writePluginJson(configDir, { url: "http://plugin.example.test:1" })
  writeConfigEnv(configDir, "ZUBUG_SERVER_URL=http://config-env.example.test:2\n")
  const config = discoverConnection({ projectDir: dir, env: {} })
  expect(config.url).toBe("http://plugin.example.test:1")
  expect(config.urlSource).toBe("plugin.json")
})

test("config.env server URL is used when env and plugin.json are absent", () => {
  const { dir, configDir } = projectFixture()
  writeConfigEnv(configDir, "ZUBUG_SERVER_URL=http://config-env.example.test:2\n")
  const config = discoverConnection({ projectDir: dir, env: {} })
  expect(config.url).toBe("http://config-env.example.test:2")
  expect(config.urlSource).toBe("config.env")
})

test("env token wins over plugin.json, config.env and the token file", () => {
  const { dir, configDir } = projectFixture()
  const tokenFile = join(configDir, "explicit-token")
  writeFileSync(tokenFile, "fake-file-token")
  writePluginJson(configDir, { token: "fake-plugin-token" })
  writeConfigEnv(configDir, "ZUBUG_TOKEN=fake-config-env-token\n")
  const config = discoverConnection({
    projectDir: dir,
    env: { ZUBUG_TOKEN: "fake-env-token", ZUBUG_TOKEN_FILE: tokenFile },
  })
  expect(config.token).toBe("fake-env-token")
  expect(config.tokenSource).toBe("env")
  expect(config.tokenFile).toBeUndefined()
})

test("plugin.json token wins over config.env and the token file", () => {
  const { dir, configDir } = projectFixture()
  const tokenFile = join(configDir, "explicit-token")
  writeFileSync(tokenFile, "fake-file-token")
  writePluginJson(configDir, { token: "fake-plugin-token" })
  writeConfigEnv(configDir, "ZUBUG_TOKEN=fake-config-env-token\n")
  const config = discoverConnection({ projectDir: dir, env: { ZUBUG_TOKEN_FILE: tokenFile } })
  expect(config.token).toBe("fake-plugin-token")
  expect(config.tokenSource).toBe("plugin.json")
})

test("config.env token wins over the token file", () => {
  const { dir, configDir } = projectFixture()
  const tokenFile = join(configDir, "explicit-token")
  writeFileSync(tokenFile, "fake-file-token")
  writeConfigEnv(configDir, "ZUBUG_TOKEN=fake-config-env-token\n")
  const config = discoverConnection({ projectDir: dir, env: { ZUBUG_TOKEN_FILE: tokenFile } })
  expect(config.token).toBe("fake-config-env-token")
  expect(config.tokenSource).toBe("config.env")
})

test("an explicit token file supplies the token when no direct token is configured", () => {
  const { dir, configDir } = projectFixture()
  const tokenFile = join(configDir, "explicit-token")
  writeFileSync(tokenFile, "  fake-file-token  \n")
  const config = discoverConnection({ projectDir: dir, env: { ZUBUG_TOKEN_FILE: tokenFile } })
  expect(config.token).toBe("fake-file-token")
  expect(config.tokenSource).toBe("token file")
  expect(config.tokenFile).toBe(tokenFile)
})

test("the default token file under the config dir is the last resort", () => {
  const { dir, configDir } = projectFixture()
  writeFileSync(join(configDir, "token"), "fake-default-token\n")
  const config = discoverConnection({ projectDir: dir, env: {} })
  expect(config.token).toBe("fake-default-token")
  expect(config.tokenSource).toBe("default token file")
  expect(config.tokenFile).toBe(join(configDir, "token"))
})

test("token file path: env wins over plugin.json, which wins over config.env", () => {
  const { dir, configDir } = projectFixture()
  const fromEnv = join(configDir, "env-token")
  const fromJson = join(configDir, "json-token")
  const fromConfigEnv = join(configDir, "config-env-token")
  writeFileSync(fromEnv, "fake-env-file-token")
  writeFileSync(fromJson, "fake-json-file-token")
  writeFileSync(fromConfigEnv, "fake-config-env-file-token")
  writePluginJson(configDir, { tokenFile: fromJson })
  writeConfigEnv(configDir, `ZUBUG_TOKEN_FILE=${fromConfigEnv}\n`)
  expect(
    discoverConnection({ projectDir: dir, env: { ZUBUG_TOKEN_FILE: fromEnv } }).token,
  ).toBe("fake-env-file-token")
  expect(discoverConnection({ projectDir: dir, env: {} }).token).toBe("fake-json-file-token")
  writePluginJson(configDir, {})
  expect(discoverConnection({ projectDir: dir, env: {} }).token).toBe("fake-config-env-file-token")
})

test("a missing token file means no token", () => {
  const { dir, configDir } = projectFixture()
  const config = discoverConnection({
    projectDir: dir,
    env: { ZUBUG_TOKEN_FILE: join(configDir, "absent-token") },
  })
  expect(config.token).toBeUndefined()
  expect(config.tokenSource).toBeUndefined()
})

test("a blank token file means no token", () => {
  const { dir, configDir } = projectFixture()
  const tokenFile = join(configDir, "blank-token")
  writeFileSync(tokenFile, "   \n")
  expect(discoverConnection({ projectDir: dir, env: { ZUBUG_TOKEN_FILE: tokenFile } }).token).toBeUndefined()
})

test("an explicit but missing token file does not fall back to the default token file", () => {
  const { dir, configDir } = projectFixture()
  writeFileSync(join(configDir, "token"), "fake-default-token")
  const config = discoverConnection({
    projectDir: dir,
    env: { ZUBUG_TOKEN_FILE: join(configDir, "absent-token") },
  })
  expect(config.token).toBeUndefined()
})

test("config.env ignores comments and strips quotes", () => {
  const { dir, configDir } = projectFixture()
  writeConfigEnv(
    configDir,
    "# a comment\n\nZUBUG_TOKEN=\"fake-token\"\nZUBUG_SERVER_URL='http://quoted.example.test'\n",
  )
  const config = discoverConnection({ projectDir: dir, env: {} })
  expect(config.token).toBe("fake-token")
  expect(config.url).toBe("http://quoted.example.test")
})

test("a malformed plugin.json is ignored", () => {
  const { dir, configDir } = projectFixture()
  writeFileSync(join(configDir, "plugin.json"), "{not json")
  writeConfigEnv(configDir, "ZUBUG_SERVER_URL=http://config-env.example.test:2\n")
  expect(discoverConnection({ projectDir: dir, env: {} }).url).toBe("http://config-env.example.test:2")
})
