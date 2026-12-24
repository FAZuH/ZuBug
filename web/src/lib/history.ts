// One shared poller for claim history, read by the chart, the inspector and
// the timeline. It polls only while one of them is mounted.
//
// The server has no "since", so the events are loaded once, as far back as the
// widest need, and after that only the newest ones, merged in by `seq`.
//
// Board tasks record their claims themselves. The live work has those of the
// last day; only the week view reads what ended before.
import { useEffect, useSyncExternalStore } from "react";

import type { AgentStateId } from "./agent-machine";
import { getBoard, getJSON, type AnyObj } from "./api";
import { BoardSource, weekOfEndings, type BoardAnswer } from "./board";
import { liveStore, type LiveSnapshot } from "./live";
import { Job, PollStore, browserHost, withTimeLimit, type PollHost } from "./poller";
import { claimHistory, holders, type ClaimSpan, type WorkItem } from "./work";

export interface HistorySnapshot {
  spans: ClaimSpan[] | null;
  error: string;
  /** Time of the last successful fetch, 0 before the first. */
  at: number;
  /** Every claim since this time is loaded; 0: everything the server has. */
  from: number;
  /** Why the board's older claims are missing or old, else "". */
  boardError: string;
}

export interface HistoryDeps extends PollHost {
  /** The newest `limit` claim events, newest first. */
  fetchEvents(limit: number, signal: AbortSignal): Promise<unknown>;
  live: { subscribe(listener: () => void): () => void; getSnapshot(): LiveSnapshot };
  /** What the board ended in the last week; never rejects. */
  fetchWeek?(): Promise<BoardAnswer>;
}

const EVERY_MS = 30_000;
const SOON_MS = 1_000;
const LIMIT_MS = 30_000;
/** Older endings do not change, and the newest are in the live work. */
const WEEK_EVERY_MS = 5 * 60_000;
const DAY_MS = 24 * 3_600_000;
/** How much the first load asks for, by days; the last is all that is kept. */
const DAY_EVENTS = 1_000;
const MOST_EVENTS = 5_000;
const NEW_EVENTS = 100;
const CLAIMING: ReadonlySet<AgentStateId | null> = new Set<AgentStateId>(["working", "holding"]);

function seqOf(event: unknown): number | null {
  const seq = (event as AnyObj | null)?.seq;
  return typeof seq === "number" ? seq : null;
}

/** Time of the last of a list that is newest first. */
function oldestOf(events: unknown[]): number {
  return Date.parse(String((events[events.length - 1] as AnyObj | null)?.ts)) || 0;
}

export class HistoryStore extends PollStore<HistorySnapshot> {
  private readonly job: Job;
  private readonly weekJob: Job;
  private week: WorkItem[] = [];
  private events: unknown[] | null = null;
  /** Every event since this time is in `events`; 0: the server has no more. */
  private from = 0;
  /** The limit of the last load from scratch. */
  private depth = 0;
  /** One entry for each mounted need. */
  private readonly needs = new Set<{ days: 1 | 7 }>();
  private reloadAt = Infinity;
  private unsubscribeLive: (() => void) | null = null;
  private work: WorkItem[] | null = null;
  private workError = "";
  private holding: string | null = null;
  private seenMove = 0;

  constructor(private readonly deps: HistoryDeps) {
    super(deps, { spans: null, error: "", at: 0, from: 0, boardError: "" });
    this.job = new Job(deps, () => this.load());
    this.weekJob = new Job(deps, () => this.loadWeek());
  }

  /** Keep the last `days` loaded until the returned function is called. */
  reach(days: 1 | 7): () => void {
    const need = { days };
    this.needs.add(need);
    if (this.events && this.tooShort() && this.listening && this.host.visible()) void this.job.run();
    if (this.listening && this.host.visible()) this.pollWeek();
    return () => {
      this.needs.delete(need);
    };
  }

  protected start(): void {
    super.start();
    this.unsubscribeLive = this.deps.live.subscribe(this.onLive);
    this.onLive();
  }

  protected stop(): void {
    super.stop();
    this.unsubscribeLive?.();
    this.unsubscribeLive = null;
  }

  protected catchUp(): Promise<void> {
    if (this.deps.fetchWeek && this.wantedDays() === 7) void this.weekJob.run();
    return this.job.run();
  }

  protected poll(): void {
    if (this.host.now() >= this.reloadAt) {
      this.reloadAt = Infinity;
      void this.job.rerun();
    } else {
      this.job.ifDue(EVERY_MS);
    }
    this.pollWeek();
  }

  private pollWeek(): void {
    if (!this.deps.fetchWeek || this.wantedDays() !== 7) return;
    this.weekJob.ifDue(this.snapshot.boardError ? EVERY_MS : WEEK_EVERY_MS);
  }

  private async loadWeek(): Promise<void> {
    const answer = await this.deps.fetchWeek!();
    this.week = answer.items;
    this.publish({ ...this.snapshot, spans: this.spans(), boardError: answer.error });
  }

  // Claims and results change who holds what: fetch the events again shortly.
  private onLive = (): void => {
    const { work, workError, moves } = this.deps.live.getSnapshot();
    const newest = moves.length ? moves[moves.length - 1].id : 0;
    const moved = moves.some((m) => m.id > this.seenMove && (CLAIMING.has(m.from) || CLAIMING.has(m.to)));
    this.seenMove = newest;
    let changed = moved;
    const workChanged = work !== this.work || workError !== this.workError;
    if (work && work !== this.work) {
      const next = holders(work);
      if (this.holding !== null && next !== this.holding) changed = true;
      this.holding = next;
    }
    this.work = work;
    this.workError = workError;
    if (changed) this.reloadAt = this.host.now() + SOON_MS;
    if (workChanged && this.events) this.publish({ ...this.snapshot, spans: this.spans() });
  };

  // Without any work list every claim would look ended, so wait for one, or
  // for the first failure.
  private spans(): ClaimSpan[] | null {
    const { work, workError } = this.deps.live.getSnapshot();
    if (!this.events || (!work && !workError)) return null;
    const live = work ?? [];
    const known = new Set(live.map((w) => w.id));
    return claimHistory(this.events, [...live, ...this.week.filter((w) => !known.has(w.id))], this.host.now());
  }

  private wantedDays(): number {
    return [...this.needs].some((n) => n.days === 7) ? 7 : 1;
  }

  /** The days wanted are not all there, and asking for more can help. */
  private tooShort(): boolean {
    return this.depth < MOST_EVENTS && this.from > this.host.now() - this.wantedDays() * DAY_MS;
  }

  private async load(): Promise<void> {
    try {
      const limit = this.wantedDays() === 7 ? MOST_EVENTS : DAY_EVENTS;
      if (!this.events) await this.loadAll(limit);
      else if (this.tooShort()) await this.loadAll(MOST_EVENTS);
      else if (!(await this.loadNew())) await this.loadAll(limit);
      // A busy day, or a wider need that came up while we were waiting.
      if (this.tooShort()) await this.loadAll(MOST_EVENTS);
    } catch (e) {
      this.publish({ ...this.snapshot, error: e instanceof Error ? e.message : String(e) });
    }
  }

  private async fetch(limit: number): Promise<unknown[]> {
    const body = await withTimeLimit(this.host, LIMIT_MS, (signal) => this.deps.fetchEvents(limit, signal));
    const events = (body as AnyObj | null)?.events;
    if (!Array.isArray(events)) throw new Error("unexpected response: no events list");
    return events;
  }

  private async loadAll(limit: number): Promise<void> {
    const events = await this.fetch(limit);
    this.depth = limit;
    this.keep(events, events.length < limit ? 0 : oldestOf(events));
  }

  /** Merge the newest events in; false when only a load from scratch will do. */
  private async loadNew(): Promise<boolean> {
    const loaded = this.events!;
    const known = new Set(loaded.map(seqOf));
    if (known.has(null)) return false;
    const newest = await this.fetch(NEW_EVENTS);
    if (newest.some((e) => seqOf(e) === null)) return false;
    const fresh = newest.filter((e) => !known.has(seqOf(e)));
    // A full answer of unknown events: there may be more in between.
    if (fresh.length >= NEW_EVENTS) return false;
    if (!fresh.length) {
      this.publish({ ...this.snapshot, error: "", at: this.host.now() });
      return true;
    }
    const all = [...fresh, ...loaded].sort((a, b) => seqOf(b)! - seqOf(a)!);
    const kept = all.slice(0, MOST_EVENTS);
    this.keep(kept, kept.length < all.length ? oldestOf(kept) : this.from);
    return true;
  }

  private keep(events: unknown[], from: number): void {
    this.events = events;
    this.from = from;
    this.publish({ ...this.snapshot, spans: this.spans(), error: "", at: this.host.now(), from });
  }
}

const boardWeek = new BoardSource(browserHost, weekOfEndings(browserHost, getBoard));

export const historyStore = new HistoryStore({
  ...browserHost,
  fetchEvents: (limit, signal) =>
    getJSON("/api/events?event=lane_claimed&event=lane_done&event=lane_blocked&limit=" + limit, signal),
  live: liveStore,
  fetchWeek: () => boardWeek.read(),
});

/** Claims of the last day, or of the last week. */
export function useHistory(days: 1 | 7 = 1): HistorySnapshot {
  // Before the subscription below, so that the first load already reaches far enough.
  useEffect(() => historyStore.reach(days), [days]);
  return useSyncExternalStore(historyStore.subscribe, historyStore.getSnapshot);
}

/** Claims that ended as done at or after `since`. */
export function finishedSince(spans: ClaimSpan[] | null, since: number): ClaimSpan[] {
  return (spans ?? []).filter((s) => s.outcome === "done" && s.end !== null && s.end >= since);
}

export function spansOf(spans: ClaimSpan[] | null, agent: string): ClaimSpan[] {
  return (spans ?? []).filter((s) => s.agent === agent);
}
