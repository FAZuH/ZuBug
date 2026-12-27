import { existsSync, readFileSync } from "node:fs"
import { isAbsolute, join, resolve } from "node:path"
import { asRecord } from "./json.js"
import { proxyServer, savedLogin } from "./zb-login.js"

// Connection configuration, highest precedence first:
//   config dir: ZUBUG_PROJECT_CONFIG_DIR env > <project>/.opencode/zubug
//   server URL: ZUBUG_SERVER_URL env > plugin.json url > config.env ZUBUG_SERVER_URL
//   token:      ZUBUG_TOKEN env > plugin.json token > config.env ZUBUG_TOKEN > token file
//   token file: ZUBUG_TOKEN_FILE env > plugin.json tokenFile > config.env ZUBUG_TOKEN_FILE
//               > <plugin project config dir>/token
// Project files live in the project config dir, default <project>/.opencode/zubug/.
// Without any of these, zb's own setup counts (zb-login.ts):
//   server URL: the workspace's `zb mcp proxy` entry, only if no token is set
//               above and there is a saved login for it
//   token:      the `zb auth login` saved for exactly the server's origin, only
//               if no token or token file is set above
// There is no default server: unconfigured means "not configured", never a
// baked-in host.
export const ENV_URL = "ZUBUG_SERVER_URL"
export const ENV_TOKEN = "ZUBUG_TOKEN"
export const ENV_TOKEN_FILE = "ZUBUG_TOKEN_FILE"
export const ENV_PROJECT_CONFIG_DIR = "ZUBUG_PROJECT_CONFIG_DIR"
export const CONFIG_DIR = join(".opencode", "zubug")
export const PLUGIN_JSON = "plugin.json"
export const CONFIG_ENV = "config.env"
export const DEFAULT_TOKEN_FILE = "token"

export type ConfigSource =
  | "env"
  | "plugin.json"
  | "config.env"
  | "token file"
  | "default token file"
  | "zb proxy entry"
  | "zb login"

export interface ConnectionConfig {
  url?: string
  urlSource?: ConfigSource
  token?: string
  tokenSource?: ConfigSource
  // Set only when the token was read from a file.
  tokenFile?: string
}

export interface DiscoveryInput {
  projectDir: string
  env?: Record<string, string | undefined>
}

export function clean(value: unknown): string | undefined {
  if (typeof value !== "string") return undefined
  const trimmed = value.trim()
  return trimmed.length > 0 ? trimmed : undefined
}

function pick<T>(
  candidates: ReadonlyArray<readonly [T | undefined, ConfigSource]>,
): { value?: T; source?: ConfigSource } {
  for (const [value, source] of candidates) {
    if (value !== undefined) return { value, source }
  }
  return {}
}

export function readJsonFile(path: string): Record<string, unknown> | undefined {
  try {
    return asRecord(JSON.parse(readFileSync(path, "utf8")) as unknown)
  } catch {
    return undefined
  }
}

export function readEnvFile(path: string): Map<string, string> {
  const values = new Map<string, string>()
  try {
    for (const line of readFileSync(path, "utf8").split("\n")) {
      const trimmed = line.trim()
      if (!trimmed || trimmed.startsWith("#")) continue
      const eq = trimmed.indexOf("=")
      if (eq <= 0) continue
      const key = trimmed.slice(0, eq).trim()
      const value = trimmed.slice(eq + 1).trim().replace(/^["']|["']$/g, "")
      if (key) values.set(key, value)
    }
  } catch {
    // optional discovery source
  }
  return values
}

function expandHome(value: string, env: Record<string, string | undefined>): string {
  const home = clean(env.HOME)
  if (!home) return value
  if (value === "~") return home
  if (value.startsWith("~/")) return join(home, value.slice(2))
  return value
}

export function projectConfigDir(
  projectDir: string,
  env: Record<string, string | undefined>,
): string {
  const override = clean(env[ENV_PROJECT_CONFIG_DIR])
  if (!override) return join(projectDir, CONFIG_DIR)
  const expanded = expandHome(override, env)
  return isAbsolute(expanded) ? expanded : resolve(projectDir, expanded)
}

function readTokenFile(path: string): string | undefined {
  try {
    return clean(readFileSync(path, "utf8"))
  } catch {
    // a missing or unreadable token file means no token
    return undefined
  }
}

export function discoverConnection(input: DiscoveryInput): ConnectionConfig {
  const env = input.env ?? {}
  const dir = projectConfigDir(input.projectDir, env)
  const pluginJson = readJsonFile(join(dir, PLUGIN_JSON))
  const configEnv = readEnvFile(join(dir, CONFIG_ENV))

  const url = pick<string>([
    [clean(env[ENV_URL]), "env"],
    [clean(pluginJson?.url), "plugin.json"],
    [clean(configEnv.get(ENV_URL)), "config.env"],
  ])
  const directToken = pick<string>([
    [clean(env[ENV_TOKEN]), "env"],
    [clean(pluginJson?.token), "plugin.json"],
    [clean(configEnv.get(ENV_TOKEN)), "config.env"],
  ])
  const explicitTokenFile =
    clean(env[ENV_TOKEN_FILE]) ?? clean(pluginJson?.tokenFile) ?? clean(configEnv.get(ENV_TOKEN_FILE))

  const defaultTokenFile = join(dir, DEFAULT_TOKEN_FILE)
  // A token somebody set, even as a file that cannot be read, is never mixed
  // with what zb knows.
  const ownToken = directToken.value !== undefined || explicitTokenFile !== undefined || existsSync(defaultTokenFile)

  if (url.value === undefined && !ownToken) {
    const server = proxyServer(input.projectDir)
    const login = server && savedLogin(server.origin, env, input.projectDir)
    if (!server || !login) return {}
    return {
      url: server.url,
      urlSource: "zb proxy entry",
      token: login.token,
      tokenSource: "zb login",
      tokenFile: login.file,
    }
  }

  const config: ConnectionConfig = {}
  if (url.value !== undefined && url.source !== undefined) {
    config.url = url.value
    config.urlSource = url.source
  }
  if (directToken.value !== undefined && directToken.source !== undefined) {
    config.token = directToken.value
    config.tokenSource = directToken.source
    return config
  }
  if (!ownToken) {
    const login = savedLogin(url.value!, env, input.projectDir)
    if (login) {
      config.token = login.token
      config.tokenSource = "zb login"
      config.tokenFile = login.file
    }
    return config
  }
  const tokenFile = explicitTokenFile ?? defaultTokenFile
  const token = readTokenFile(tokenFile)
  if (token !== undefined) {
    config.token = token
    config.tokenSource = explicitTokenFile ? "token file" : "default token file"
    config.tokenFile = tokenFile
  }
  return config
}
