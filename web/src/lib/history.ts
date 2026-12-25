// One shared store for claim history, read by the chart, the inspector and the
// timeline.
//
// Board tasks record their newest claim themselves. The live work has those of
// the last day (`openWork` asks for what ended today and yesterday); only the
// week view reads what ended before, and only while it is mounted.
import { useEffect, useSyncExternalStore } from "react";

import { getBoard } from "./api";
import { BoardSource, weekOfEndings, type BoardAnswer } from "./board";
import { liveStore, type LiveSnapshot } from "./live";
import { Job, PollStore, browserHost, type PollHost } from "./poller";
import { claimHistory, type ClaimSpan, type WorkItem } from "./work";

export interface HistorySnapshot {
  spans: ClaimSpan[] | null;
  /** Why the work is old or missing, else "". */
  error: string;
  /** Time of the work, 0 before the first. */
  at: number;
  /** The week's endings have been asked for and answered. */
  weekRead: boolean;
  /** Why the week's endings are missing or old, else "". */
  weekError: string;
}

export interface HistoryDeps extends PollHost {
  live: { subscribe(listener: () => void): () => void; getSnapshot(): LiveSnapshot };
  /** What the board ended in the last week; never rejects. */
  fetchWeek(): Promise<BoardAnswer>;
}

const RETRY_MS = 30_000;
/** Older endings do not change, and the newest are in the live work. */
const WEEK_EVERY_MS = 5 * 60_000;

export class HistoryStore extends PollStore<HistorySnapshot> {
  private readonly weekJob: Job;
  private week: WorkItem[] = [];
  /** One entry for each mounted need. */
  private readonly needs = new Set<{ days: 1 | 7 }>();
  private unsubscribeLive: (() => void) | null = null;
  private work: WorkItem[] | null = null;

  constructor(private readonly deps: HistoryDeps) {
    super(deps, { spans: null, error: "", at: 0, weekRead: false, weekError: "" });
    this.weekJob = new Job(deps, () => this.loadWeek());
  }

  /** Keep the last `days` loaded until the returned function is called. */
  reach(days: 1 | 7): () => void {
    const need = { days };
    this.needs.add(need);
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
    return this.wantsWeek() ? this.weekJob.run() : Promise.resolve();
  }

  protected poll(): void {
    this.pollWeek();
  }

  private wantsWeek(): boolean {
    return [...this.needs].some((n) => n.days === 7);
  }

  private pollWeek(): void {
    if (this.wantsWeek()) this.weekJob.ifDue(this.snapshot.weekError ? RETRY_MS : WEEK_EVERY_MS);
  }

  private async loadWeek(): Promise<void> {
    const answer = await this.deps.fetchWeek();
    this.week = answer.items;
    this.publish({ ...this.snapshot, spans: this.spans(), weekRead: true, weekError: answer.error });
  }

  private onLive = (): void => {
    const { work, workError, workAt } = this.deps.live.getSnapshot();
    if (work === this.work && workError === this.snapshot.error && workAt === this.snapshot.at) return;
    this.work = work;
    this.publish({ ...this.snapshot, spans: this.spans(), error: workError, at: workAt });
  };

  // Without the live work the newest claims are missing, so wait for it.
  private spans(): ClaimSpan[] | null {
    const { work } = this.deps.live.getSnapshot();
    if (!work) return null;
    const known = new Set(work.map((w) => w.id));
    return claimHistory([...work, ...this.week.filter((w) => !known.has(w.id))], this.host.now());
  }
}

const boardWeek = new BoardSource(browserHost, weekOfEndings(browserHost, getBoard));

export const historyStore = new HistoryStore({
  ...browserHost,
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
