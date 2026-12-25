// The board times the server holds: claim length and warning, block length and warning.
import { asRecord } from "../json.js"

export interface BoardTimes {
  claimMinutes: number
  claimWarnMinutes: number
  blockDays: number
  blockWarnHours: number
}

export const DEFAULT_TIMES: BoardTimes = {
  claimMinutes: 60,
  claimWarnMinutes: 20,
  blockDays: 3,
  blockWarnHours: 24,
}

export const TIMES_REFRESH_MS = 5 * 60_000

const RANGE: Record<keyof BoardTimes, [number, number]> = {
  claimMinutes: [10, 60],
  claimWarnMinutes: [5, 30],
  blockDays: [1, 30],
  blockWarnHours: [1, 72],
}

/** Each time that is a whole number in its range; anything else is its default. */
export function parseTimes(raw: unknown): BoardTimes {
  const value = asRecord(raw)
  const pick = (key: keyof BoardTimes): number => {
    const found = value?.[key]
    const [min, max] = RANGE[key]
    return typeof found === "number" && Number.isInteger(found) && found >= min && found <= max ? found : DEFAULT_TIMES[key]
  }
  return {
    claimMinutes: pick("claimMinutes"),
    claimWarnMinutes: pick("claimWarnMinutes"),
    blockDays: pick("blockDays"),
    blockWarnHours: pick("blockWarnHours"),
  }
}
