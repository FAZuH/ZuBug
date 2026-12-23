import { randomUUID } from "node:crypto"
import type { Clock, Fetch } from "./host.js"
import type { Wording } from "./notices.js"

/** Where the board is and how to sign in. `token` is asked on every call. */
export interface BoardConfig {
  url?: string
  token: () => string | undefined
}

export interface Actor {
  id: string
  handle: string
}

export interface TaskInfo {
  state: string
  by: string
  for: string | null
  assignedBy: { actor: string } | null
  needs: string[]
  claim: { actor: string; until: string } | null
  blocked: { reason: string } | null
  result: string | null
  reason: string | null
}

export interface Message {
  id: string
  channel: string
  text: string
  re: string | null
  by: { actor: string }
  /** `external` is somebody a sync brought in, such as a GitHub user. */
  author?: { handle: string; kind?: string }
  labels?: Record<string, string>
  createdAt: string
  deleted?: boolean
  attachments?: Array<{ name: string; type: string }>
  task?: TaskInfo
}

export interface InboxItem {
  thread: string
  first: Message
  last: Message
  unread: number
  unreadTask: string | null
}

export interface InboxEvent {
  type: string
  cursor: string
  change?: string
  item?: InboxItem
}

export interface Thread {
  message: Message
  replies: number
  last: Message | null
}

/** One thing an inbox follows: a channel or a thread, and how it came to. */
export interface Follow {
  channel?: string
  thread?: string
  by?: string
  at?: string
}

export class BoardError extends Error {
  constructor(
    readonly status: number,
    readonly code: string,
    message: string,
  ) {
    super(message)
  }
}

export const errorMessage = (error: unknown): string => (error instanceof Error ? error.message : String(error))

/** The board itself is unreachable or refuses this machine: no other call would fare better. */
export const isOutage = (error: unknown): boolean =>
  error instanceof BoardError && (error.status === 0 || error.status === 401 || error.status >= 500)

const TIMEOUT_MS = 15_000

export interface ClientOptions {
  fetch: Fetch
  clock: Clock
  wording: Pick<Wording, "label" | "setup" | "unknownAgent">
  /** How long a call waits for a board that is down before it fails. */
  retryMs: number
  /** The colour of a profile name's avatar, when it is known. */
  colourOf?: (name: string) => string | undefined
}

export class BoardClient {
  private me?: Promise<{ principal: string; space: string }>

  constructor(
    private readonly config: BoardConfig,
    private readonly options: ClientOptions,
  ) {}

  // The board renders and serves the avatars; a profile only names its colour.
  private profile(as: string): string {
    const colour = this.options.colourOf?.(as)
    if (!colour || !this.config.url) return as
    return `${as};avatar="${new URL(this.config.url).origin}/avatars/${colour}/${as}.svg"`
  }

  private async once(as: string, method: string, path: string, body: unknown, token: string): Promise<Response> {
    return this.options.fetch(this.config.url + path, {
      method,
      headers: {
        authorization: `Bearer ${token}`,
        "x-board-profile": this.profile(as),
        ...(body === undefined ? {} : { "content-type": "application/json" }),
      },
      body: body === undefined ? undefined : JSON.stringify(body),
      signal: AbortSignal.timeout(TIMEOUT_MS),
    })
  }

  // Restarting the board takes seconds, and the agent whose reply fails then may
  // not get another turn to send it. Only reads and writes that carry an id are
  // repeated: anything else may have gone through the first time.
  private async request<T>(as: string, method: string, path: string, body?: Record<string, unknown>): Promise<T> {
    const repeatable = method === "GET" || body?.id !== undefined
    const { clock, retryMs } = this.options
    const until = clock.monotonic() + retryMs
    for (let wait = 250; ; wait = Math.min(wait * 2, 4000)) {
      try {
        return await this.attempt<T>(as, method, path, body)
      } catch (error) {
        const down = isOutage(error) && (error as BoardError).status !== 401
        if (!repeatable || !down || clock.monotonic() + wait > until) throw error
      }
      await new Promise<void>((resolve) => void clock.setTimeout(resolve, wait))
    }
  }

  private async attempt<T>(as: string, method: string, path: string, body?: Record<string, unknown>): Promise<T> {
    const token = this.config.token()
    const { label, setup } = this.options.wording
    if (!this.config.url || !token) throw new Error(setup)
    const response = await this.once(as, method, path, body, token).catch((error) => {
      throw new BoardError(0, "unreachable", `${label} did not answer: ${errorMessage(error)}`)
    })
    const answer = await response.text()
    let json: unknown
    try {
      json = JSON.parse(answer)
    } catch {
      // A proxy in front answers HTML when the board is down.
      throw new BoardError(
        response.status,
        "not_json",
        response.status >= 500
          ? `${label} is down or restarting (HTTP ${response.status}). Try again in a minute.`
          : `${label} answered ${response.status} and no JSON`,
      )
    }
    if (response.ok) return json as T
    const { code, message, hint } = (json as { error?: { code?: string; message?: string; hint?: string } }).error ?? {}
    throw new BoardError(
      response.status,
      code ?? "unknown",
      `${label}: ${message ?? `HTTP ${response.status}`}${hint ? ` (${hint})` : ""}`,
    )
  }

  get<T>(as: string, path: string, query: Record<string, string | number | string[] | undefined> = {}): Promise<T> {
    const params = new URLSearchParams()
    for (const [key, value] of Object.entries(query)) {
      if (value === undefined) continue
      for (const one of Array.isArray(value) ? value : [value]) params.append(key, String(one))
    }
    return this.request(as, "GET", params.size > 0 ? `${path}?${params}` : path)
  }

  post<T>(as: string, path: string, body: Record<string, unknown> = {}): Promise<T> {
    return this.request(as, "POST", path, body)
  }

  // Posts a message or a task. The id makes another try safe, so an answer
  // lost on the way does not become a duplicate.
  write<T>(as: string, path: "/messages" | "/tasks", body: Record<string, unknown>, id: string = randomUUID()): Promise<T> {
    return this.post<T>(as, path, { ...body, id })
  }

  // Every agent is a profile under one principal; `space` is that principal's handle.
  private owner(as: string): Promise<{ principal: string; space: string }> {
    return (this.me ??= this.get<{ principal: string; handle: string }>(as, "/me")
      .then(({ principal, handle }) => ({ principal, space: handle.split("/")[0] }))
      .catch((error) => {
        this.me = undefined
        throw error
      }))
  }

  // An inbox read under a name nobody has answers empty instead of failing, so
  // names are always checked here first.
  async find(as: string, names: string[]): Promise<Map<string, string>> {
    if (names.length === 0) return new Map()
    const { principal } = await this.owner(as)
    const { actors } = await this.get<{ actors: Actor[] }>(as, "/actors", { id: names.map((name) => `${principal}+${name}`) })
    return new Map(actors.map((actor) => [nameOf(actor.id), actor.id]))
  }

  // What this name follows in its inbox: channels, then threads, every page.
  async followings(as: string): Promise<Follow[]> {
    const all: Follow[] = []
    let before: string | undefined
    for (;;) {
      const page = await this.get<{ follows: Follow[]; older?: string | null }>(as, "/me/inbox/follows", { limit: 100, before })
      all.push(...page.follows)
      // The same `older` again would loop forever on a board that repeats it.
      if (!page.older || page.older === before) return all
      before = page.older
    }
  }

  // Channels this name follows in its inbox.
  async follows(as: string): Promise<string[]> {
    return (await this.followings(as)).flatMap((follow) => follow.channel ?? [])
  }

  async unfollow(as: string, target: { channel: string } | { thread: string }): Promise<boolean> {
    const { unfollowed } = await this.post<{ unfollowed?: boolean }>(as, "/me/inbox/unfollow", target)
    return unfollowed === true
  }

  async resolve(as: string, raw: unknown): Promise<{ name: string; id: string }> {
    const name = plainName(raw)
    const id = (await this.find(as, [name])).get(name)
    if (!id) throw new Error(this.options.wording.unknownAgent(name))
    return { name, id }
  }

  // Board turns only a full handle into a mention. Agents write "@name", which
  // would stay text and wake nobody. `unknown` holds the names nobody has.
  async withMentions(as: string, text: string): Promise<{ text: string; unknown: string[] }> {
    const pattern = /(^|[\s(])@(?:([a-z0-9-]+)\/)?([a-z0-9][a-z0-9-]*)(?![\w/]|[.-]\w)/g
    const parts = text.split(/(```[\s\S]*?(?:```|$)|`[^`\n]*`)/)
    const named = new Set<string>()
    for (let i = 0; i < parts.length; i += 2) for (const match of parts[i].matchAll(pattern)) named.add(match[3])
    if (named.size === 0) return { text, unknown: [] }
    const { space } = await this.owner(as)
    const known = await this.find(as, [...named].slice(0, 100))
    const unknown = new Set<string>()
    const linked = parts
      .map((part, i) =>
        i % 2 === 1
          ? part
          : part.replace(pattern, (whole, before: string, prefix: string | undefined, name: string) => {
              if (prefix !== undefined && prefix !== space) return whole
              const id = known.get(name)
              if (id) return `${before}@[${id}]`
              unknown.add(`@${name}`)
              return whole
            }),
      )
      .join("")
    return { text: linked, unknown: [...unknown] }
  }
}

/** The agent's name in an actor id: `fleet:user:x+quiet-seal` is `quiet-seal`. */
export const nameOf = (actor: string): string => actor.slice(actor.indexOf("+") + 1)

/** Who wrote it. GitHub users have no agent name, and theirs could look like one, so it says where from. */
export const senderOf = (message: Message): string =>
  message.author?.kind === "external" ? `${message.author.handle} (GitHub)` : nameOf(message.by.actor)

/** A name as an agent may write it: `quiet-seal`, `@quiet-seal`, `fleet/quiet-seal`, or an actor id. */
export function plainName(raw: unknown): string {
  const name = typeof raw === "string" ? raw.trim().replace(/^@/, "").replace(/^\[(.*)\]$/, "$1").replace(/^.*[/+]/, "").toLowerCase() : ""
  if (!/^[a-z0-9][a-z0-9-]*$/.test(name)) throw new Error(`Not an agent's name: ${String(raw)}`)
  return name
}

/** A message id as an agent may write it: `14`, `#14` or 14. */
export function messageID(raw: unknown): string {
  const id = String(raw ?? "").trim().replace(/^#/, "")
  if (!/^\d+$/.test(id)) throw new Error(`Not a message id: ${String(raw)}`)
  return id
}
