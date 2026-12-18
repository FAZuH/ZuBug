// Ships via zb from configs/plugins/; loaded from the workspace .opencode/plugins/.
import type { Plugin } from "@opencode-ai/plugin"
import { join } from "node:path"

type Env = Record<string, string | undefined>

function nonEmptyEnv(name: string, env: Env = process.env): string | undefined {
  const value = env[name]?.trim()
  return value ? value : undefined
}

function expandHome(value: string, env: Env = process.env): string {
  const home = nonEmptyEnv("HOME", env)
  if (!home) return value
  if (value === "~") return home
  if (value.startsWith("~/")) return join(home, value.slice(2))
  return value
}

// Config dir resolution: ZUBUG_CONFIG_DIR > XDG_CONFIG_HOME/zubug > HOME/.config/zubug.
export function configDir(env: Env = process.env): string {
  const zubug = nonEmptyEnv("ZUBUG_CONFIG_DIR", env)
  if (zubug) return expandHome(zubug, env)
  const xdg = nonEmptyEnv("XDG_CONFIG_HOME", env)
  if (xdg) return join(expandHome(xdg, env), "zubug")
  const home = nonEmptyEnv("HOME", env)
  if (home) return join(home, ".config", "zubug")
  throw new Error(
    `Cannot resolve the ZuBug config directory: HOME, XDG_CONFIG_HOME and ZUBUG_CONFIG_DIR are unset. ` +
      `Set one of them or set DISCORD_NOTIFY_SECRETS_FILE to the secrets file's path.`
  )
}

export async function resolveSecretsFile(env: Env = process.env): Promise<string> {
  const override = nonEmptyEnv("DISCORD_NOTIFY_SECRETS_FILE", env)
  if (override) {
    return override
  }
  const candidate = join(configDir(env), "secrets", "discord", "notify.key")
  if (await Bun.file(candidate).exists()) {
    return candidate
  }
  throw new Error(
    `Secrets file not found at ${candidate}. ` +
      `Provision it at ${candidate} (mode 0600) with two lines, the Discord webhook URL and the numeric user ID, ` +
      `or set ZUBUG_CONFIG_DIR/XDG_CONFIG_HOME/HOME to relocate the config directory, ` +
      `or set DISCORD_NOTIFY_SECRETS_FILE to the file's path. See the README.md in that directory.`
  )
}
const MAX_RETRIES = 3
const INITIAL_DELAY_MS = 1000

const SEVERITY_COLORS: Record<string, number> = {
  critical: 0x8b0000,
  high: 0xe74c3c,
  medium: 0xf1c40f,
  low: 0x2ecc71,
  info: 0x95a5a6,
}
const DEFAULT_COLOR = 0x95a5a6

interface Finding {
  title: string
  id?: string
  severity: string
  score?: number
  cvss_version?: string
  vector?: string
  band?: string
  platform?: string
  handle?: string
  program_state?: string
  summary: string
  evidence?: string
  next_step?: string
}

interface DiscordEmbedField {
  name: string
  value: string
  inline: boolean
}

interface DiscordWebhookPayload {
  username: string
  content: string
  allowed_mentions: {
    parse: string[]
  }
  embeds: Array<{
    title: string
    color: number
    fields: DiscordEmbedField[]
    footer: {
      text: string
    }
    timestamp: string
  }>
}

async function delay(ms: number): Promise<void> {
  return new Promise(resolve => setTimeout(resolve, ms))
}

async function readSecrets(): Promise<{ webhookUrl: string; userId: string }> {
  const secretsFile = await resolveSecretsFile()
  try {
    const file = Bun.file(secretsFile)
    const content = await file.text()
    const lines = content.trim().split('\n').filter(line => line.trim())

    if (lines.length < 2) {
      throw new Error(`Secrets file must contain at least 2 lines (webhook URL and user ID). Found ${lines.length} line(s).`)
    }

    const webhookUrl = lines[0].trim()
    const userId = lines[1].trim()

    if (!webhookUrl.startsWith('https://discord.com/api/webhooks/')) {
      throw new Error('Invalid webhook URL format. Must be a Discord webhook URL.')
    }

    if (!userId.match(/^\d+$/)) {
      throw new Error('User ID must be a numeric string.')
    }

    return { webhookUrl, userId }
  } catch (error) {
    if ((error as any).code === 'ENOENT') {
      throw new Error(`Secrets file not found at ${secretsFile}`)
    }
    throw error
  }
}

async function sendDiscordWebhook(
  webhookUrl: string,
  payload: DiscordWebhookPayload,
  retryCount = 0
): Promise<string> {
  try {
    const response = await fetch(webhookUrl, {
      method: 'POST',
      headers: {
        'Content-Type': 'application/json',
        'User-Agent': 'Mozilla/5.0 (X11; Linux x86_64) zubug-discord-notify/1.0',
      },
      body: JSON.stringify(payload),
    })

    if (response.status === 204 || response.ok) {
      return '✅ Discord notification sent successfully'
    }

    if (response.status >= 400 && response.status < 500) {
      const errorText = await response.text()
      throw new Error(`Discord API error (${response.status}): ${errorText}`)
    }

    if (retryCount < MAX_RETRIES - 1) {
      const delayMs = INITIAL_DELAY_MS * Math.pow(2, retryCount)
      await delay(delayMs)
      return sendDiscordWebhook(webhookUrl, payload, retryCount + 1)
    }

    throw new Error(`Discord webhook failed after ${MAX_RETRIES} retries (${response.status})`)
  } catch (error) {
    if (retryCount < MAX_RETRIES - 1 && ((error as any).cause?.code === 'ECONNREFUSED' || (error as any).cause?.code === 'ETIMEDOUT')) {
      const delayMs = INITIAL_DELAY_MS * Math.pow(2, retryCount)
      await delay(delayMs)
      return sendDiscordWebhook(webhookUrl, payload, retryCount + 1)
    }
    throw error
  }
}

function cleanString(value: unknown): string | undefined {
  if (typeof value !== 'string') {
    return undefined
  }
  const trimmed = value.trim()
  return trimmed ? trimmed : undefined
}

function scoreValue(value: unknown): number | undefined {
  if (typeof value === 'number' && Number.isFinite(value)) {
    return value
  }
  if (typeof value === 'string' && value.trim()) {
    const parsed = Number(value.trim())
    return Number.isFinite(parsed) ? parsed : undefined
  }
  return undefined
}

function truncate(value: string, maxLength: number): string {
  if (value.length <= maxLength) {
    return value
  }
  if (maxLength <= 3) {
    return value.slice(0, maxLength)
  }
  return value.slice(0, maxLength - 3) + '...'
}

function normalizeEvidencePath(value: string): string | undefined {
  const segments = value.split('/').filter(segment => segment !== '' && segment !== '.')
  const anchorIndex = segments.findIndex(segment => segment === 'hunts' || segment === 'findings')
  let relative = anchorIndex >= 0 ? segments.slice(anchorIndex) : segments
  if (relative[0] === 'findings') {
    relative = relative.slice(0, 4)
  } else if (relative[0] === 'hunts') {
    relative = relative.slice(0, 2)
  }
  while (relative[0] === '..') {
    relative = relative.slice(1)
  }
  return relative.length ? relative.join('/') : undefined
}

function severityLabel(severity: string): string {
  const known: Record<string, string> = {
    critical: 'Critical',
    high: 'High',
    medium: 'Medium',
    low: 'Low',
    info: 'Info',
  }
  const normalized = severity.trim().toLowerCase()
  return known[normalized] ?? normalized.replace(/\b\w/g, char => char.toUpperCase())
}

function payoutSegment(band: string): string {
  return band.trim().replace(/^(?:critical|high|medium|low|info)\b[\s;:\-]*(?=\$)/i, '').trim()
}

function programUrl(platform: string | undefined, handle: string | undefined): string | undefined {
  const cleanHandle = handle?.trim().replace(/^\/+|\/+$/g, '')
  if (!cleanHandle) {
    return undefined
  }
  const normalized = platform?.trim().toLowerCase().replace(/[\s\-_]+/g, '') ?? ''
  if (normalized === 'hackerone') {
    return `https://hackerone.com/${encodeURIComponent(cleanHandle)}`
  }
  if (normalized === 'bugcrowd') {
    return `https://bugcrowd.com/${encodeURIComponent(cleanHandle)}`
  }
  return undefined
}

export function buildDiscordPayload(finding: Finding): DiscordWebhookPayload {
  const title = cleanString(finding.title) ?? ''
  const id = cleanString(finding.id)
  const severity = cleanString(finding.severity) ?? ''
  const score = scoreValue(finding.score)
  const cvssVersion = cleanString(finding.cvss_version)
  const vector = cleanString(finding.vector)
  const band = cleanString(finding.band)
  const platform = cleanString(finding.platform)
  const handle = cleanString(finding.handle)
  const programState = cleanString(finding.program_state)
  const summary = cleanString(finding.summary) ?? ''
  const evidence = normalizeEvidencePath(cleanString(finding.evidence) ?? '')
  const nextStep = cleanString(finding.next_step)

  const label = severityLabel(severity)
  const severityText = score !== undefined
    ? `${score} ${label}${cvssVersion ? ` (CVSS ${cvssVersion})` : ''}`
    : label

  const segments: string[] = [severityText]
  if (band) {
    const payout = payoutSegment(band)
    if (payout) {
      segments.push(payout)
    }
  }

  const url = programUrl(platform, handle)
  const platformDisplay = platform && url ? `[${platform}](${url})` : platform
  const programName = [platform, handle].filter(Boolean).join('/')
  if (programName || programState) {
    const programSegment = programName
      ? `${programName}${programState ? ` (${programState})` : ''}`
      : `(${programState})`
    segments.push(programSegment)
  }

  const fields: DiscordEmbedField[] = []
  const severityFieldValue = vector ? `${severityText}\n${vector}` : severityText
  fields.push({
    name: 'Severity',
    value: truncate(severityFieldValue, 1024),
    inline: false,
  })
  if (band) {
    fields.push({ name: 'Band', value: truncate(band, 1024), inline: false })
  }
  fields.push({
    name: 'Finding',
    value: truncate(summary, 300),
    inline: false,
  })
  if (platform || handle || programState) {
    const programFieldName = [platformDisplay, handle].filter(Boolean).join(' ')
    const programFieldValue = programFieldName
      ? `${programFieldName}${programState ? ` (${programState})` : ''}`
      : `(${programState})`
    fields.push({
      name: 'Program',
      value: truncate(programFieldValue, 1024),
      inline: false,
    })
  }
  if (evidence) {
    fields.push({ name: 'Evidence', value: truncate(evidence, 200), inline: false })
  }
  if (nextStep) {
    fields.push({ name: 'Next', value: truncate(nextStep, 1024), inline: false })
  }

  const embedTitle = id ? `${id}: ${title}` : title

  return {
    username: 'ZuBug',
    content: truncate(segments.join(' | '), 220),
    allowed_mentions: { parse: [] },
    embeds: [{
      title: truncate(embedTitle, 128),
      color: SEVERITY_COLORS[severity.trim().toLowerCase()] ?? DEFAULT_COLOR,
      fields,
      footer: { text: 'OpenCode Agent' },
      timestamp: new Date().toISOString(),
    }],
  }
}

function normalizeFinding(input: unknown): Finding | undefined {
  if (!input || typeof input !== 'object' || Array.isArray(input)) {
    return undefined
  }
  const finding = input as Record<string, unknown>
  const title = cleanString(finding.title)
  const severity = cleanString(finding.severity)
  const summary = cleanString(finding.summary)
  if (!title || !severity || !summary) {
    return undefined
  }
  return {
    title,
    id: cleanString(finding.id),
    severity,
    score: scoreValue(finding.score),
    cvss_version: cleanString(finding.cvss_version),
    vector: cleanString(finding.vector),
    band: cleanString(finding.band),
    platform: cleanString(finding.platform),
    handle: cleanString(finding.handle),
    program_state: cleanString(finding.program_state),
    summary,
    evidence: cleanString(finding.evidence),
    next_step: cleanString(finding.next_step),
  }
}

// Modern plugin module shape (beta-19124 dropped the legacy `Plugin` helper
// export from @opencode-ai/plugin — plain {id, setup} is the supported form).
export default {
  id: "zubug.discord-notify",
  setup: async (ctx) => {
    await ctx.tool.transform((tools) => {
      tools.add({
        name: "discord-notify",
        description: "Send a ZuBug finding notification to Discord. Pass one finding object; the plugin builds the message. Never pings anyone.",
        input: {
          type: "object",
          properties: {
            finding: {
              type: "object",
              description: "One finding to notify about",
              properties: {
                title: { type: "string", description: "Plain-language title: in general terms, what an attacker can do and the impact; no internal details the reader would not know (no endpoint paths, parameter names, function or class names, internal IDs, or target-system file paths)" },
                id: { type: "string", description: "Finding reference, e.g. hunt finding ref" },
                severity: { type: "string", description: "critical|high|medium|low|info (case-insensitive)" },
                score: { type: "number", description: "CVSS score" },
                cvss_version: { type: "string", description: "CVSS version, e.g. 3.1 or 4.0" },
                vector: { type: "string", description: "CVSS vector" },
                band: { type: "string", description: "Estimated band incl. payout, e.g. High; $5,000-$15,000" },
                platform: { type: "string", description: "Platform, e.g. HackerOne" },
                handle: { type: "string", description: "Program handle, e.g. gitlab" },
                program_state: { type: "string", description: "Program state, e.g. open, paid" },
                summary: { type: "string", description: "Plain-language summary for a reader who does not know this program or asset: general impact only, e.g. 'an attacker can read files they should not be able to reach'; leave out internal details that mean nothing without internal knowledge (no endpoint paths, parameter names, function or class names, internal IDs, or target-system file paths)" },
                evidence: { type: "string", description: "Evidence is the finding directory relative to the top-level hunting root (the directory containing hunts/ and findings/), e.g. findings/<platform>/<handle>/<finding>; not the evidence file inside it, never relative to the finding directory itself, never absolute" },
                next_step: { type: "string", description: "Next step, e.g. submit-decision text" },
              },
              required: ["title", "severity", "summary"],
              additionalProperties: false,
            },
          },
          required: ["finding"],
          additionalProperties: false,
        },
        execute: async (input) => {
          try {
            const finding = normalizeFinding((input as any)?.finding)
            if (!finding) {
              throw new Error('finding must be an object with non-empty title, severity and summary')
            }

            const { webhookUrl } = await readSecrets()
            const payload = buildDiscordPayload(finding)

            const result = await sendDiscordWebhook(webhookUrl, payload)
            return { content: result }
          } catch (error) {
            // Throw, not return: a returned string is a successful tool call,
            // so the agent would treat a dead notification channel as sent.
            throw new Error(
              `Discord notification failed: ${error instanceof Error ? error.message : String(error)}`
            )
          }
        },
      })
    })
  },
}
