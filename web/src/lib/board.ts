// Reading the board's tasks: which requests, how many pages, and what is kept
// when the board is not there or fails. `lib/work.ts` says what a task means.
import type { AnyObj, BoardReply } from "./api";
import { withTimeLimit, type PollHost } from "./poller";
import { expireWork, workFromBoard, type BoardRead, type WorkItem } from "./work";

/** One request; null: this server has no board. */
export type BoardGet = (path: string, signal: AbortSignal) => Promise<BoardReply | null>;

/** All the work one kind of read finds; null: this server has no board. */
export type BoardLoad = (signal: AbortSignal) => Promise<WorkItem[] | null>;

export interface BoardAnswer {
  items: WorkItem[];
  /** Why the last read failed, else "". */
  error: string;
  /** Time of the last read that found a board, 0 before the first. */
  at: number;
}

/** Below the live store's own limit: lanes are not shown before the board answers. */
const LIMIT_MS = 8_000;
/** The most one answer holds. */
const PAGE = 500;
const MOST_PAGES = 20;
const DAY_MS = 24 * 3_600_000;
/** A smaller difference between the clocks is the answer's age and rounding. */
const SKEW_MS = 30_000;

function path(route: "tasks" | "events", params: [string, string][]): string {
  return "/board/api/" + route + "?" + new URLSearchParams([["channel", "hunts/"], ...params]);
}

function listOf(body: AnyObj, key: "tasks" | "events"): unknown[] {
  const list = body?.[key];
  if (!Array.isArray(list)) throw new Error("unexpected answer from the board: no " + key + " list");
  return list;
}

/** Every page of a task list; null: no board. `skew`: how far its clock is ahead. */
async function allTasks(
  host: PollHost,
  get: BoardGet,
  signal: AbortSignal,
  params: [string, string][] = [],
): Promise<{ tasks: unknown[]; skew: number } | null> {
  const tasks: unknown[] = [];
  let skew = 0;
  let after = "";
  for (let page = 0; page < MOST_PAGES; page++) {
    const reply = await get(path("tasks", [["limit", String(PAGE)], ...params, ...(after ? [["after", after] as [string, string]] : [])]), signal);
    if (!reply) {
      if (page === 0) return null;
      throw new Error("unexpected answer from the board: a page is missing");
    }
    const list = listOf(reply.body, "tasks");
    tasks.push(...list);
    const ahead = reply.date - host.now();
    if (page === 0 && Math.abs(ahead) > SKEW_MS) skew = ahead;
    const cursor = reply.body.cursor;
    if (list.length < PAGE || typeof cursor !== "string" || !cursor || cursor === after) break;
    after = cursor;
  }
  return { tasks, skew };
}

async function events(get: BoardGet, signal: AbortSignal, labels: string[]): Promise<unknown[]> {
  const reply = await get(path("events", [...labels.map((l): [string, string] => ["label", l]), ["last", "100"]]), signal);
  if (!reply) throw new Error("unexpected answer from the board: no events");
  return listOf(reply.body, "events");
}

/** `ended-day=` for today and the days before it, in UTC as the label is. */
function endedOn(days: number, now: number): [string, string] {
  const list = Array.from({ length: days }, (_, i) => new Date(now - i * DAY_MS).toISOString().slice(0, 10));
  return ["label", "ended-day=" + list.join("|")];
}

/**
 * The times that only an event knows: when a lease ran out, or blocked work got
 * stuck. Asked for once for each claim that needs one.
 */
const LOOKUPS = [
  { outcome: "lapsed", type: "task.expired", labels: ["board.task=ready", "claimed-by"] },
  // `blocked-by` is set after the block: asking for it would miss the event.
  { outcome: "blocked", type: "task.blocked", labels: ["board.task=blocked"] },
] as const;

/** An event cut down to what a time needs: its task's message would be an old one. */
interface TimeEvent {
  type: string;
  createdAt: unknown;
  payload: { id: unknown };
}

/** Open work, and what ended today, yesterday, or among the newest 100 endings. */
export function openWork(host: PollHost, get: BoardGet): BoardLoad {
  /** null: asked, and the board's events no longer say. */
  const times = new Map<string, TimeEvent | null>();

  return async (signal) => {
    const open = await allTasks(host, get, signal);
    if (!open) return null;
    const now = host.now();
    const [endings, ended] = await Promise.all([
      events(get, signal, ["board.task=completed|failed|canceled"]),
      allTasks(host, get, signal, [["state", "all"], endedOn(2, now + open.skew)]),
    ]);
    const read: BoardRead = { tasks: [...open.tasks, ...(ended?.tasks ?? [])], events: endings };
    const parse = () =>
      workFromBoard({ tasks: read.tasks, events: [...read.events, ...[...times.values()].filter((e) => e !== null)] }, now, open.skew);

    const items = parse();
    let asked = false;
    for (const { outcome, type, labels } of LOOKUPS) {
      const keyOf = (item: WorkItem) => [item.id, outcome, item.claim!.start].join(" ");
      const untimed = items.filter((i) => i.claim?.outcome === outcome && i.claim.end === null && !times.has(keyOf(i)));
      if (!untimed.length) continue;
      try {
        // Newest last, so the newest of a task wins.
        const found = new Map<string, TimeEvent>();
        for (const raw of await events(get, signal, [...labels])) {
          const event = raw as Partial<TimeEvent> | null;
          if (event?.type !== type) continue;
          found.set("#" + String(event.payload?.id), { type, createdAt: event.createdAt, payload: { id: event.payload?.id } });
        }
        for (const item of untimed) times.set(keyOf(item), found.get(item.id) ?? null);
        asked = true;
      } catch {
        // Only a time is missing: the work itself is known.
      }
    }
    return asked ? parse() : items;
  };
}

/** What ended in the last 7 days, for the week's timeline. */
export function weekOfEndings(host: PollHost, get: BoardGet): BoardLoad {
  return async (signal) => {
    // 7 days back from now reach into an 8th calendar day.
    const read = (day: [string, string]) => allTasks(host, get, signal, [["state", "all"], day]);
    const asked = endedOn(8, host.now());
    let ended = await read(asked);
    // Only an answer says how far the board's clock is off: ask again if that changes the days.
    const days = ended && endedOn(8, host.now() + ended.skew);
    if (days && days[1] !== asked[1]) ended = await read(days);
    return ended && workFromBoard({ tasks: ended.tasks, events: [] }, host.now(), ended.skew);
  };
}

/** One kind of read, one at a time, that keeps the last work while the board fails. */
export class BoardSource {
  private items: WorkItem[] = [];
  private at = 0;
  private error = "";
  private pending: Promise<void> | null = null;
  /** The last read ran into its time limit: the next one is not waited for. */
  private slow = false;

  constructor(
    private readonly host: PollHost,
    private readonly load: BoardLoad,
  ) {}

  /** Never rejects. */
  read(): Promise<BoardAnswer> {
    const slow = this.slow;
    this.pending ??= this.fetch().finally(() => {
      this.pending = null;
    });
    return slow ? Promise.resolve(this.answer()) : this.pending.then(() => this.answer());
  }

  private answer(): BoardAnswer {
    // Nothing will say that a claim in old work has ended but the clock.
    const items = this.error ? expireWork(this.items, this.host.now()) : this.items;
    return { items, error: this.error, at: this.at };
  }

  private async fetch(): Promise<void> {
    const startedAt = this.host.now();
    try {
      const items = await withTimeLimit(this.host, LIMIT_MS, this.load);
      this.items = items ?? [];
      this.at = items ? this.host.now() : 0;
      this.error = "";
      this.slow = false;
    } catch (e) {
      this.error = e instanceof Error ? e.message : String(e);
      this.slow = this.host.now() - startedAt >= LIMIT_MS;
    }
  }
}
