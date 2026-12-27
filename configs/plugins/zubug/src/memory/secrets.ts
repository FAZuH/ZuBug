// Refuse a memory note that looks like it holds a credential or a token,
// before it leaves the machine. It is a heuristic, deliberately conservative
// about common secret shapes and assignments without banning ordinary prose
// about login behavior.

const PREFIXED: RegExp[] = [
  /-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----/i,
  /\b(?:gh[pousr]|ghs|gho|ghu|ghr)_[A-Za-z0-9]{20,}\b/,
  /\bgithub_pat_[A-Za-z0-9_]{20,}\b/,
  /\bsk-(?:proj-|svcacct-|admin-)?[A-Za-z0-9_-]{16,}\b/,
  /\bxox[baprs]-[A-Za-z0-9-]{10,}\b/,
  /\b(?:AKIA|ASIA)[0-9A-Z]{16}\b/,
  /\bAIza[0-9A-Za-z_-]{30,}\b/,
  /\beyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\b/,
]

const HEADERS: RegExp[] = [
  /\b(?:authorization|proxy-authorization)\s*[:=]\s*\S+/i,
  /\b(?:set-)?cookie\s*[:=]\s*\S+/i,
  /\bBearer\s+[A-Za-z0-9._~+/=-]{8,}/i,
  /https?:\/\/[^/\s:@]+:[^/\s@]+@/i,
]

const KEYWORD =
  "(?:password|passwd|pwd|passphrase|passcode|secret|token|api[_-]?key|apikey|access[_-]?key|private[_-]?key|client[_-]?secret|session[_-]?id|sessionid|auth[_-]?token|cookie|credential|creds?)"

const ASSIGNED = new RegExp(`\\b${KEYWORD}\\s*(?:[:=]|->)\\s*["'\`]?(\\S+)`, "gi")
const PROSE = new RegExp(`\\b${KEYWORD}\\s+(?:is|was)\\s+["'\`]?(\\S+)`, "gi")
const OPAQUE = /(?:^|[^A-Za-z0-9+/=_-])([A-Za-z0-9+/=_-]{32,})(?=$|[^A-Za-z0-9+/=_-])/g
const LONG_TOKEN = /^[A-Za-z0-9+/=_-]{32,}$/
const HEX = /^[0-9a-fA-F]{24,}$/

function opaque(value: string): boolean {
  if (!LONG_TOKEN.test(value)) return false
  if (HEX.test(value)) return value.length >= 32
  const classes =
    (/[a-z]/.test(value) ? 1 : 0) +
    (/[A-Z]/.test(value) ? 1 : 0) +
    (/[0-9]/.test(value) ? 1 : 0) +
    (/[+/=_-]/.test(value) ? 1 : 0)
  return classes >= 3
}

function secretValue(value: string): boolean {
  const cleaned = value.replace(/^[.,;:!?()\[\]{}"'\`]+|[.,;:!?()\[\]{}"'\`]+$/g, "")
  if (cleaned.length < 6) return false
  const mixed = /[A-Za-z]/.test(cleaned) && /[0-9]/.test(cleaned)
  return mixed || cleaned.length >= 12 || opaque(cleaned)
}

/** True when the text looks like it carries a credential or token value. */
export function looksLikeCredential(text: string): boolean {
  if (PREFIXED.some((pattern) => pattern.test(text))) return true
  if (HEADERS.some((pattern) => pattern.test(text))) return true
  for (const assigned of text.matchAll(ASSIGNED)) {
    if (secretValue(assigned[1]!)) return true
  }
  for (const prose of text.matchAll(PROSE)) {
    if (secretValue(prose[1]!)) return true
  }
  for (const match of text.matchAll(OPAQUE)) {
    if (opaque(match[1]!)) return true
  }
  return false
}
