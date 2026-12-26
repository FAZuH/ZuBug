// Per-program memory settings: URL and role tokens, read like the other
// plugin settings, highest precedence first:
//   env        ZUBUG_MEMORY_URL / ZUBUG_MEMORY_TOKEN / ZUBUG_MEMORY_SUMMARIZER_TOKEN
//   plugin.json memoryUrl / memoryToken / memorySummarizerToken
//   config.env the same env names
// Unset or incomplete means memory is off and nothing changes.
import { join } from "node:path"
import { clean, projectConfigDir, readEnvFile, readJsonFile } from "../config.js"

export const ENV_MEMORY_URL = "ZUBUG_MEMORY_URL"
export const ENV_MEMORY_TOKEN = "ZUBUG_MEMORY_TOKEN"
export const ENV_MEMORY_SUMMARIZER_TOKEN = "ZUBUG_MEMORY_SUMMARIZER_TOKEN"

export type MemorySource = "env" | "plugin.json" | "config.env"

export interface MemoryConfig {
  url?: string
  urlSource?: MemorySource
  /** optmem role `agent`: read, view, recall and note. */
  token?: string
  tokenSource?: MemorySource
  /** optmem role `summarizer`: read due jobs and submit summaries. */
  summarizerToken?: string
  summarizerTokenSource?: MemorySource
}

export interface MemoryDiscoveryInput {
  projectDir: string
  env?: Record<string, string | undefined>
}

function pick(
  candidates: ReadonlyArray<readonly [string | undefined, MemorySource]>,
): { value?: string; source?: MemorySource } {
  for (const [value, source] of candidates) {
    if (value !== undefined) return { value, source }
  }
  return {}
}

export function discoverMemory(input: MemoryDiscoveryInput): MemoryConfig {
  const env = input.env ?? {}
  const dir = projectConfigDir(input.projectDir, env)
  const pluginJson = readJsonFile(join(dir, "plugin.json"))
  const configEnv = readEnvFile(join(dir, "config.env"))

  const url = pick([
    [clean(env[ENV_MEMORY_URL]), "env"],
    [clean(pluginJson?.memoryUrl), "plugin.json"],
    [clean(configEnv.get(ENV_MEMORY_URL)), "config.env"],
  ])
  const token = pick([
    [clean(env[ENV_MEMORY_TOKEN]), "env"],
    [clean(pluginJson?.memoryToken), "plugin.json"],
    [clean(configEnv.get(ENV_MEMORY_TOKEN)), "config.env"],
  ])
  const summarizerToken = pick([
    [clean(env[ENV_MEMORY_SUMMARIZER_TOKEN]), "env"],
    [clean(pluginJson?.memorySummarizerToken), "plugin.json"],
    [clean(configEnv.get(ENV_MEMORY_SUMMARIZER_TOKEN)), "config.env"],
  ])

  const config: MemoryConfig = {}
  if (url.value !== undefined && url.source !== undefined) {
    config.url = url.value
    config.urlSource = url.source
  }
  if (token.value !== undefined && token.source !== undefined) {
    config.token = token.value
    config.tokenSource = token.source
  }
  if (summarizerToken.value !== undefined && summarizerToken.source !== undefined) {
    config.summarizerToken = summarizerToken.value
    config.summarizerTokenSource = summarizerToken.source
  }
  return config
}

export interface ActiveMemory {
  url: string
  token: string
  summarizerToken?: string
}

/** `undefined` when memory is off: without a URL and an agent token it does nothing. */
export function activeMemory(config: MemoryConfig): ActiveMemory | undefined {
  if (!config.url || !config.token) return undefined
  return {
    url: config.url,
    token: config.token,
    ...(config.summarizerToken ? { summarizerToken: config.summarizerToken } : {}),
  }
}
