// One shared poller for claim history, read by the chart, the inspector and
// the timeline. It polls only while one of them is mounted.
import { useSyncExternalStore } from "react";

import type { AgentStateId } from "./agent-machine";
import { getJSON, type AnyObj } from "./api";
import { liveStore, type LiveSnapshot } from "./live";
import { Job, PollStore, browserHost, type PollHost } from "./poller";
import { claimHistory, holders, type ClaimSpan, type WorkItem } from "./work";

export interface HistorySnapshot {
  spans: ClaimSpan[] | null;
  error: string;
  /** Time of the last successful fetch, 0 before the first. */
  at: number;
  /** Every claim since this time is loaded; 0: everything the server has. */
  from: number;
}

export interface HistoryDeps extends PollHost {
  fetchEvents(): Promise<unknown>;
  live: { subscribe(listener: () => void): () => void; getSnapshot(): LiveSnapshot };
}

const EVERY_MS = 30_000;
const SOON_MS = 1_000;
const CLAIMING: ReadonlySet<AgentStateId | null> = new Set<AgentStateId>(["working", "holding"]);

export class HistoryStore extends PollStore<HistorySnapshot> {
  private readonly job: Job;
  private events: unknown[] | null = null;
  private reloadAt = Infinity;
  private unsubscribeLive: (() => void) | null = null;
  private work: WorkItem[] | null = null;
  private workError = "";
  private holding: string | null = null;
  private seenMove = 0;

  constructor(private readonly deps: HistoryDeps) {
    super(deps, { spans: null, error: "", at: 0, from: 0 });
    this.job = new Job(deps, () => this.load());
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
    return this.job.run();
  }

  protected poll(): void {
    if (this.host.now() >= this.reloadAt) {
      this.reloadAt = Infinity;
      void this.job.rerun();
    } else {
      this.job.ifDue(EVERY_MS);
    }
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
    return claimHistory(this.events, work ?? [], this.host.now());
  }

  private async load(): Promise<void> {
    try {
      const body = (await this.deps.fetchEvents()) as AnyObj | null;
      if (!Array.isArray(body?.events)) throw new Error("unexpected response: no events list");
      this.events = body.events;
      this.publish({ spans: this.spans(), error: "", at: this.host.now(), from: 0 });
    } catch (e) {
      this.publish({ ...this.snapshot, error: e instanceof Error ? e.message : String(e) });
    }
  }
}

export const historyStore = new HistoryStore({
  ...browserHost,
  fetchEvents: () => getJSON("/api/events?event=lane_claimed&event=lane_done&event=lane_blocked&limit=5000"),
  live: liveStore,
});

/** Claims of the last day, or of the last week. */
export function useHistory(_days: 1 | 7 = 1): HistorySnapshot {
  return useSyncExternalStore(historyStore.subscribe, historyStore.getSnapshot);
}

/** Claims that ended as done at or after `since`. */
export function finishedSince(spans: ClaimSpan[] | null, since: number): ClaimSpan[] {
  return (spans ?? []).filter((s) => s.outcome === "done" && s.end !== null && s.end >= since);
}

export function spansOf(spans: ClaimSpan[] | null, agent: string): ClaimSpan[] {
  return (spans ?? []).filter((s) => s.agent === agent);
}
