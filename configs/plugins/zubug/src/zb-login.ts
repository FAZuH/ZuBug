import { existsSync, lstatSync, readFileSync } from "node:fs"
import { join, resolve } from "node:path"
import { asRecord } from "./json.js"

// What `zb` itself already knows about the server: the `zb mcp proxy` entry of
// the workspace and the logins of `zb auth login`. The rules follow
// crates/cli/src/client.rs and auth.rs. Anything missing or odd means nothing.

type Env = Record<string, string | undefined>

interface Origin {
  scheme: "http" | "https"
  /** `scheme://host:port`, the name a login is saved under. */
  key: string
}

/** `undefined` also when `fetch` would go elsewhere than `zb` would. */
function originOf(address: string): Origin | undefined {
  const match = /^(https?):\/\/([^/]+)(\/.*)?$/i.exec(address.trim())
  if (!match) return undefined
  const scheme = match[1]!.toLowerCase() as Origin["scheme"]
  const authority = match[2]!
  if (/[@?#\\\s\x00-\x1f\x7f]/.test(authority)) return undefined
  const parts = /^(\[[^\]]+\]|[^:[\]]+)(?::(\d+))?$/.exec(authority)
  if (!parts) return undefined
  const host = parts[1]!.toLowerCase()
  const port = Number(parts[2] ?? (scheme === "http" ? 80 : 443))
  if (port < 1 || port > 65535) return undefined
  try {
    const parsed = new URL(address.trim())
    if (parsed.hostname !== host || Number(parsed.port || (scheme === "http" ? 80 : 443)) !== port) return undefined
  } catch {
    return undefined
  }
  return { scheme, key: `${scheme}://${host}:${port}` }
}

function readJson(path: string): Record<string, unknown> | undefined {
  try {
    return asRecord(JSON.parse(readFileSync(path, "utf8")) as unknown)
  } catch {
    return undefined
  }
}

/** The names `zb mcp connect` owns. */
const ZB_KEY = /^zb(-\d+|-[0-9a-fA-F]{8})?$/

function proxyAddress(entry: unknown): string | undefined {
  const record = asRecord(entry)
  if (!record || record.disabled === true || record.enabled === false) return undefined
  const command = record.command
  if (!Array.isArray(command) || command[1] !== "mcp" || command[2] !== "proxy" || command[3] !== "--url")
    return undefined
  return typeof command[4] === "string" ? command[4] : undefined
}

/** The server of the workspace's proxy entry. `undefined` if two entries name two servers. */
export function proxyServer(projectDir: string): { url: string; origin: string } | undefined {
  const config = readJson(join(projectDir, ".opencode", "opencode.json"))
  const servers = asRecord(asRecord(config?.mcp)?.servers) ?? {}
  const found = new Map<string, string>()
  for (const [name, entry] of Object.entries(servers)) {
    const address = ZB_KEY.test(name) ? proxyAddress(entry) : undefined
    if (address === undefined) continue
    const origin = originOf(address)
    // `zb mcp proxy` speaks plain http only.
    if (origin?.scheme !== "http") continue
    const url = new URL(address.trim())
    url.search = ""
    url.hash = ""
    if (url.pathname === "/") url.pathname = "/mcp"
    found.set(origin.key, url.toString())
  }
  if (found.size !== 1) return undefined
  const [[origin, url]] = [...found] as [[string, string]]
  return { url, origin }
}

function set(value: string | undefined): value is string {
  return value !== undefined && value.trim() !== ""
}

/** Where `zb` keeps its logins. A relative directory counts from the project. */
function credentialsFile(env: Env, projectDir: string): string | undefined {
  const home = set(env.HOME) ? env.HOME : undefined
  const expand = (value: string): string | undefined => {
    if (value !== "~" && !value.startsWith("~/")) return resolve(projectDir, value)
    return home && join(home, value.slice(2))
  }
  let dir: string | undefined
  if (set(env.ZUBUG_CONFIG_DIR)) dir = expand(env.ZUBUG_CONFIG_DIR)
  else if (set(env.XDG_CONFIG_HOME)) {
    const base = expand(env.XDG_CONFIG_HOME)
    dir = base && join(base, "zubug")
  } else dir = home && join(home, ".config", "zubug")
  return dir && join(dir, "credentials.json")
}

/** The token saved for exactly this origin, from a file that `zb` would accept. */
export function savedLogin(address: string, env: Env, projectDir: string): { token: string; file: string } | undefined {
  const origin = originOf(address)
  const file = credentialsFile(env, projectDir)
  if (!origin || !file || !existsSync(file)) return undefined
  try {
    const stat = lstatSync(file)
    if (!stat.isFile() || (stat.mode & 0o077) !== 0) return undefined
  } catch {
    return undefined
  }
  const credentials = readJson(file)
  const servers = credentials?.version === 1 ? asRecord(credentials.servers) : undefined
  if (!servers) return undefined
  // zb refuses the whole file for one bad entry.
  if (Object.values(servers).some((entry) => typeof asRecord(entry)?.token !== "string")) return undefined
  const token = (asRecord(servers[origin.key])?.token as string | undefined)?.trim()
  return token && !/[\s\x00-\x1f\x7f]/.test(token) ? { token, file } : undefined
}
