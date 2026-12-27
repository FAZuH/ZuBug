// Whether this machine takes campaign work, and what it tells the server about itself.
import { execFile } from "node:child_process"
import { existsSync } from "node:fs"
import { join } from "node:path"
import { CONFIG_ENV, PLUGIN_JSON, projectConfigDir, readEnvFile, readJsonFile } from "../config.js"
import { asRecord } from "../json.js"
import type { Ready } from "./protocol.js"

export const ENV_CAMPAIGNS = "ZUBUG_CAMPAIGNS"
const ON = new Set(["1", "true", "on", "yes"])
const CONTEXT_WATCH = "opencode-context-watch"

/** The `campaigns` setting: env, then plugin.json, then config.env. Off unless set. */
export function enrolled(projectDir: string, env: Record<string, string | undefined>): boolean {
  const dir = projectConfigDir(projectDir, env)
  const value =
    env[ENV_CAMPAIGNS]?.trim() ||
    (readJsonFile(join(dir, PLUGIN_JSON))?.campaigns ?? readEnvFile(join(dir, CONFIG_ENV)).get(ENV_CAMPAIGNS))
  return value === true || ON.has(String(value).trim().toLowerCase())
}

/** The directory `zb init` set up. Only its plugin instance checks in. */
export const isWorkspace = (directory: string): boolean =>
  readJsonFile(join(directory, ".zubug"))?.role === "workspace"

/** The `zb` the workspace runs as its MCP server, else the one on PATH. */
function zbCommand(directory: string): string {
  const servers = asRecord(asRecord(readJsonFile(join(directory, ".opencode", "opencode.json"))?.mcp)?.servers) ?? {}
  for (const [name, entry] of Object.entries(servers)) {
    const command = asRecord(entry)?.command
    if (/^zb(-|$)/.test(name) && Array.isArray(command) && typeof command[0] === "string") return command[0]
  }
  return "zb"
}

export function zbVersion(directory: string): Promise<string> {
  return new Promise((resolve) => {
    execFile(zbCommand(directory), ["--version"], { timeout: 5_000 }, (error, stdout) => {
      resolve(error ? "" : (/\d+\.\d+\.\d+\S*/.exec(stdout)?.[0] ?? ""))
    })
  })
}

/** The parts of the v2 context that say what is loaded here. */
export interface AgentSource {
  list?(input?: { location?: { directory?: string } }): Promise<unknown>
}

export interface ReadySource {
  model?: {
    list?: (input?: { location?: { directory?: string } }) => Promise<unknown>
    default?: (input?: { location?: { directory?: string } }) => Promise<unknown>
  }
  plugin?: { list?: () => Promise<unknown> }
  agent?: AgentSource
}

const listData = async (call: (() => Promise<unknown>) | undefined): Promise<unknown[] | undefined> => {
  try {
    const answer = await call?.()
    const data = asRecord(answer)?.data ?? answer
    return Array.isArray(data) ? data : undefined
  } catch {
    return undefined
  }
}

/** Whether the workspace's OpenCode has an agent with this id. */
export async function hasAgent(ctx: ReadySource, directory: string, id: string): Promise<boolean> {
  const agents = await listData(ctx.agent?.list && (() => ctx.agent!.list!({ location: { directory } })))
  return Array.isArray(agents) && agents.some((one) => asRecord(one)?.id === id)
}

export async function readiness(ctx: ReadySource, directory: string): Promise<Ready> {
  const data = async (call: (() => Promise<unknown>) | undefined): Promise<unknown> => {
    try {
      return asRecord(await call?.())?.data
    } catch {
      return undefined
    }
  }
  const [model, plugins, foreman, coordinator] = await Promise.all([
    data(ctx.model?.default && (() => ctx.model!.default!())),
    data(ctx.plugin?.list && (() => ctx.plugin!.list!())),
    hasAgent(ctx, directory, "foreman"),
    hasAgent(ctx, directory, "coordinator"),
  ])
  return {
    workspace:
      isWorkspace(directory) &&
      ["AGENTS.md", ".opencode/agents", ".opencode/plugins"].every((path) => existsSync(join(directory, path))) &&
      foreman &&
      coordinator,
    model: asRecord(model) !== undefined,
    context_watch:
      Array.isArray(plugins) &&
      plugins.some((one) => asRecord(one)?.id === CONTEXT_WATCH && asRecord(asRecord(one)?.state)?.status === "active"),
  }
}
