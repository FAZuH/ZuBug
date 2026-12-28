// The doorbell: one held /events request per process leader, waking the watcher
// when the board has news. It never delivers; the watcher's own sweep does.
import type { Clock, Fetch } from "../../lib/host.js"
import type { Watcher } from "../../lib/watcher.js"
import {
  DOORBELL_GAP_MS,
  DOORBELL_MAX_RETRY_MS,
  DOORBELL_RETRY_MS,
  DOORBELL_TIMEOUT_MARGIN_MS,
  DOORBELL_WAIT_MS,
} from "./settings.js"

export interface DoorbellSeams {
  waitMs?: number
  gapMs?: number
  retryMs?: number
  maxRetryMs?: number
  timeoutMs?: number
}

export interface DoorbellOptions {
  url: string
  token: () => string | undefined
  fetch: Fetch
  watcher: () => Watcher
  clock: Clock
  seams?: DoorbellSeams
}

export interface Doorbell {
  /** Starts holding when this instance leads and a session is registered; aborts otherwise. */
  check(): void
  /** Aborts the held request and stops for good. */
  stop(): void
}

interface Page {
  events?: unknown[]
  cursor?: unknown
  error?: { code?: unknown }
}

export function startDoorbell(options: DoorbellOptions): Doorbell {
  const { url, token, fetch, watcher, clock } = options
  const waitMs = options.seams?.waitMs ?? DOORBELL_WAIT_MS
  const gapMs = options.seams?.gapMs ?? DOORBELL_GAP_MS
  const retryMs = options.seams?.retryMs ?? DOORBELL_RETRY_MS
  const maxRetryMs = options.seams?.maxRetryMs ?? DOORBELL_MAX_RETRY_MS
  const timeoutMs = options.seams?.timeoutMs ?? waitMs + DOORBELL_TIMEOUT_MARGIN_MS

  let stopped = false
  let active = false
  let generation = 0
  let cursor: string | undefined
  let failures = 0
  let timer: unknown
  let trailing: unknown
  let lastWake = -Infinity
  let controller: AbortController | undefined

  const hasSession = (): boolean => Object.keys(watcher().sessions).length > 0
  const leads = (): boolean => watcher().leads()

  const clearTimer = (): void => {
    if (timer !== undefined) {
      clock.clearTimeout(timer)
      timer = undefined
    }
  }
  const clearTrailing = (): void => {
    if (trailing !== undefined) {
      clock.clearTimeout(trailing)
      trailing = undefined
    }
  }
  const cancel = (): void => {
    if (!active && !controller && timer === undefined && trailing === undefined) return
    generation += 1
    if (controller) {
      controller.abort()
      controller = undefined
    }
    clearTimer()
    clearTrailing()
    active = false
  }

  const wakeNow = (): void => {
    if (stopped || !leads() || !hasSession()) return
    const now = clock.monotonic()
    if (now - lastWake >= gapMs) {
      lastWake = now
      watcher().wake()
      return
    }
    if (trailing !== undefined) return
    const delay = Math.max(0, lastWake + gapMs - now)
    trailing = clock.setTimeout(() => {
      trailing = undefined
      if (stopped || !leads() || !hasSession()) return
      lastWake = clock.monotonic()
      watcher().wake()
    }, delay)
    ;(trailing as { unref?: () => void }).unref?.()
  }

  const schedule = (delay: number): void => {
    clearTimer()
    if (stopped) return
    timer = clock.setTimeout(() => {
      timer = undefined
      void tick()
    }, delay)
    ;(timer as { unref?: () => void }).unref?.()
  }

  const failed = (): void => {
    failures += 1
    const delay = Math.min(retryMs * 2 ** (failures - 1), maxRetryMs)
    schedule(delay)
  }

  const tick = async (): Promise<void> => {
    const gen = generation
    if (stopped || !leads() || !hasSession()) {
      active = false
      return
    }
    let secret: string | undefined
    try {
      secret = token()
    } catch {
      failed()
      return
    }
    if (!secret) {
      failed()
      return
    }
    const params = new URLSearchParams()
    if (cursor !== undefined) params.set("after", cursor)
    params.set("wait", String(Math.ceil(waitMs / 1000)))
    const abort = new AbortController()
    controller = abort
    const timeout = clock.setTimeout(() => abort.abort(), timeoutMs)
    let response: Response | undefined
    let page: Page | undefined
    try {
      response = await fetch(`${url}/events?${params}`, {
        method: "GET",
        headers: { authorization: `Bearer ${secret}`, "x-board-profile": "zubug" },
        signal: abort.signal,
      })
      const text = await response.text()
      try {
        page = JSON.parse(text) as Page
      } catch {
        page = undefined
      }
    } catch {
      response = undefined
    } finally {
      clock.clearTimeout(timeout)
      if (controller === abort) controller = undefined
    }
    if (gen !== generation || stopped) return
    if (!response) {
      failed()
      return
    }
    if (response.status === 400 && (page?.error?.code === "invalid_cursor" || page?.error?.code === "cursor_expired")) {
      cursor = undefined
      failures = 0
      schedule(0)
      return
    }
    if (!response.ok || !page || typeof page !== "object") {
      failed()
      return
    }
    failures = 0
    if (typeof page.cursor === "string") cursor = page.cursor
    if (Array.isArray(page.events) && page.events.length > 0) wakeNow()
    if (!leads() || !hasSession()) {
      active = false
      return
    }
    schedule(0)
  }

  const check = (): void => {
    if (stopped) return
    if (!leads() || !hasSession()) {
      cancel()
      return
    }
    if (active) return
    active = true
    void tick()
  }

  const stop = (): void => {
    if (stopped) return
    stopped = true
    cancel()
    clearTrailing()
  }

  return { check, stop }
}
