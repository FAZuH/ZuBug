// How long claims and blocks on the board last. The route is newer than the
// board itself, so an older server has no times to show.
import { notifyUnauthenticated, type AnyObj } from "./api";

export interface BoardTimes {
  claimMinutes: number;
  claimWarnMinutes: number;
  blockDays: number;
  blockWarnHours: number;
}

export type TimeKey = keyof BoardTimes;
/** The times as typed. */
export type TimeDraft = Record<TimeKey, string>;

export interface TimeField {
  key: TimeKey;
  group: "Claims" | "Blocks";
  label: string;
  unit: string;
  min: number;
  max: number;
  /** Said after the range. */
  more: string;
}

export const TIME_FIELDS: readonly TimeField[] = [
  { key: "claimMinutes", group: "Claims", label: "Claim length", unit: "min", min: 10, max: 60, more: " The agent can renew." },
  { key: "claimWarnMinutes", group: "Claims", label: "Warn before the end", unit: "min", min: 5, max: 30, more: "" },
  { key: "blockDays", group: "Blocks", label: "Block length", unit: "days", min: 1, max: 30, more: " An agent can choose another length for one block, from 1 hour." },
  { key: "blockWarnHours", group: "Blocks", label: "Warn before the end", unit: "hours", min: 1, max: 72, more: "" },
];

const URL = "/board/api/zubug/settings";

/** null: the answer is not the four times. */
async function timesIn(r: Response): Promise<BoardTimes | null> {
  if (!(r.headers.get("content-type") ?? "").startsWith("application/json")) return null;
  const body = (await r.json()) as AnyObj | null;
  if (!body) return null;
  const times = {} as BoardTimes;
  for (const { key, min, max } of TIME_FIELDS) {
    const value = body[key];
    if (typeof value !== "number" || !Number.isInteger(value) || value < min || value > max) return null;
    times[key] = value;
  }
  return times;
}

/** null: this server has no board times. Without a board it answers with the web app's own page. */
export async function loadTimes(signal?: AbortSignal): Promise<BoardTimes | null> {
  const r = await fetch(URL, { signal, credentials: "same-origin" });
  if (r.status === 401) notifyUnauthenticated();
  if (r.status === 404) return null;
  if (!r.ok) throw new Error(r.status + " from the board");
  return timesIn(r);
}

async function refusal(r: Response): Promise<string> {
  try {
    const { error } = (await r.json()) as { error?: { message?: unknown } };
    if (typeof error?.message === "string" && error.message) return error.message;
  } catch {
    // No JSON: the status is all there is to say.
  }
  return "Not saved (" + r.status + ").";
}

/** What the server saved. */
export async function saveTimes(times: BoardTimes): Promise<BoardTimes> {
  const r = await fetch(URL, {
    method: "PUT",
    credentials: "same-origin",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(times),
  });
  if (r.status === 401) notifyUnauthenticated();
  // An answer that cannot be read confirms nothing.
  const saved = r.ok ? await timesIn(r.clone()).catch(() => null) : null;
  if (!saved) throw new Error(await refusal(r));
  return saved;
}

export function draftOf(times: BoardTimes): TimeDraft {
  return Object.fromEntries(TIME_FIELDS.map((f) => [f.key, String(times[f.key])])) as TimeDraft;
}

/** `times` is null while any field is wrong; `errors` says which and why. */
export function parseDraft(draft: TimeDraft): { times: BoardTimes | null; errors: Partial<Record<TimeKey, string>> } {
  const errors: Partial<Record<TimeKey, string>> = {};
  const times = {} as BoardTimes;
  for (const { key, min, max } of TIME_FIELDS) {
    const value = Number(draft[key]);
    if (draft[key].trim() && Number.isInteger(value) && value >= min && value <= max) times[key] = value;
    else errors[key] = "Use a whole number from " + min + " to " + max + ".";
  }
  if (times.claimMinutes !== undefined && times.claimWarnMinutes !== undefined && times.claimWarnMinutes >= times.claimMinutes) {
    errors.claimWarnMinutes = "Must be less than the claim length.";
  }
  if (times.blockDays !== undefined && times.blockWarnHours !== undefined && times.blockWarnHours >= times.blockDays * 24) {
    errors.blockWarnHours = "Must be less than the block length.";
  }
  return { times: Object.keys(errors).length ? null : times, errors };
}

/** Runs `run` at most once at a time: calls while one is running do nothing. */
export function singleFlight<A extends unknown[]>(run: (...args: A) => Promise<void>): (...args: A) => Promise<void> {
  let running = false;
  return async (...args) => {
    if (running) return;
    running = true;
    try {
      await run(...args);
    } finally {
      running = false;
    }
  };
}
