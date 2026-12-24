// One shared poller for agents and work: the sidebar and the pages read the
// same snapshot, so they cannot disagree and nothing is fetched twice.
//
// The two are asked at different times. An answer that would move an agent is
// therefore held until the other side has answered a question asked no earlier,
// so that no state is shown that never was. Nothing waits for a side that
// fails, or past the next answer of the side that is waiting. Two rare gaps
// stay: a change while both requests are on their way, and a second open page,
// because the server repeats its last answer for work for up to 3 s.
//
// The clock alone does not say that a lease ran out, it may have been renewed
// just before: at its end the server is asked, the claim stands until the
// answer is there, and only when that request fails the clock decides.
//
// Work is the lanes and the board's tasks, asked together. A failing board does
// not fail the work: `lib/board.ts` answers with what it had, and why.
import { useEffect, useSyncExternalStore } from "react";

import { deriveAgents, movesBetween, type AgentMove, type LiveAgent } from "./agent-machine";
import { applyPresenceOverrides, type PresenceOverride } from "./agents";
import { getBoard, getJSON, getLanes, type AnyObj } from "./api";
import { BoardSource, openWork, type BoardAnswer } from "./board";
import { Job, PollStore, browserHost, withTimeLimit, type PollHost } from "./poller";
import { expireWork, holders, joinWork, workFromLanes, type WorkItem } from "./work";

export type { AgentMove, LiveAgent } from "./agent-machine";

export interface LiveSnapshot {
  agents: LiveAgent[] | null;
  work: WorkItem[] | null;
  agentsError: string;
  workError: string;
  /** Why the board's work is old or missing, else "". */
  boardError: string;
  /** Time of the board's work, 0 while none has been read. */
  boardAt: number;
  /** Time of the last successful fetch, 0 before the first. */
  agentsAt: number;
  workAt: number;
  /** Newest last, at most 50; the first load makes none. */
  moves: AgentMove[];
}

export interface LiveDeps extends PollHost {
  fetchAgents(signal: AbortSignal): Promise<unknown>;
  fetchWork(signal: AbortSignal): Promise<unknown>;
  /** The board's work; never rejects and has its own time limit. */
  fetchBoard?(): Promise<BoardAnswer>;
}

const PACE = { fast: { agents: 5_000, work: 10_000 }, slow: { agents: 30_000, work: 60_000 } };
const MOVE_LIMIT = 50;
const LIMIT_MS = 15_000;
/**
 * An answer to "has this lease ended?" that leaves less than this may be the
 * server's 3 s old one, or rounding: asking again at that end would loop.
 */
const REPEAT_MS = 5_000;

const EMPTY: LiveSnapshot = {
  agents: null,
  work: null,
  agentsError: "",
  workError: "",
  boardError: "",
  boardAt: 0,
  agentsAt: 0,
  workAt: 0,
  moves: [],
};

/** A claim whose end by the clock is at or before `time`. */
function endsBy(item: WorkItem, time: number): boolean {
  return item.leaseEndsAt !== null && item.leaseEndsAt <= time;
}

function message(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}

type Side = "agents" | "work";
const OTHER: Record<Side, Side> = { agents: "work", work: "agents" };

/** The last successful answer of one side, shown or not. */
interface Answer<T> {
  data: T;
  askedAt: number;
  at: number;
}

/** The part of the presence rows that moves agents. */
function states(rows: AnyObj[]): string {
  return rows
    .map((r) => JSON.stringify([r.agent, r.state]))
    .sort()
    .join();
}

/** The list inside a response body; anything else counts as a failed fetch. */
function listOf(body: unknown, key: string): unknown[] {
  const list = (body as AnyObj | null)?.[key];
  if (!Array.isArray(list)) throw new Error("unexpected response: no " + key + " list");
  return list;
}

export class LiveStore extends PollStore<LiveSnapshot> {
  private readonly jobs: Record<Side, Job>;
  private agentsAnswer: Answer<AnyObj[]> | null = null;
  private workAnswer: Answer<WorkItem[]> | null = null;
  private readonly errors: Record<Side, string> = { agents: "", work: "" };
  private board = { boardError: "", boardAt: 0 };
  /** When each request still waiting for its response was made. */
  private readonly out: Partial<Record<Side, number>> = {};
  /** Sides whose last answer would move an agent and is not shown yet. */
  private readonly unshown = new Set<Side>();
  /** Those of them for which the other side has been asked. */
  private readonly waiting = new Set<Side>();
  private refreshed: (() => void)[] = [];
  /** The presence rows on screen, pending command results applied. */
  private rows: AnyObj[] | null = null;
  private work: WorkItem[] | null = null;
  /** The rows behind the last derivation; null makes the next one silent. */
  private derived: AnyObj[] | null = null;
  private overrides: PresenceOverride[] = [];
  private nextLeaseEnd = Infinity;
  /** When the latest request for work was made, and the latest failed one. */
  private workAsked = -Infinity;
  private workFailed = -Infinity;
  private fastCount = 0;
  private moveId = 0;

  constructor(private readonly deps: LiveDeps) {
    super(deps, EMPTY);
    this.jobs = {
      agents: new Job(deps, () => this.load("agents")),
      work: new Job(deps, () => this.load("work")),
    };
  }

  /** Raise the pace until the returned function is called. */
  fast(): () => void {
    this.fastCount++;
    if (this.listening && this.host.visible()) this.poll();
    return () => {
      this.fastCount--;
    };
  }

  /** Resolves once both lists show data newer than this call. */
  refresh(): Promise<void> {
    if (!this.host.visible()) return Promise.resolve();
    return Promise.all([this.jobs.agents.rerun(), this.jobs.work.rerun()]).then(() =>
      this.unshown.size ? new Promise<void>((done) => this.refreshed.push(done)) : undefined,
    );
  }

  /** Show a command's returned presence until the server row moves. */
  applyPresence(agent: string, presence: AnyObj): void {
    const row = this.agentsAnswer?.data.find((r) => r.agent === agent);
    if (!this.rows || !row) return;
    const override = { agent, before: JSON.stringify(row), after: presence };
    this.overrides = [...this.overrides.filter((o) => o.agent !== agent), override];
    this.rows = this.rows.map((r) => (r.agent === agent ? { ...r, ...presence } : r));
    this.derive({});
  }

  protected catchUp(): Promise<void> {
    // Both are asked now, so what was asked before is no longer waited for.
    this.waiting.clear();
    return Promise.all([this.jobs.agents.run(), this.jobs.work.run()]).then(() => undefined);
  }

  protected poll(): void {
    const pace = this.fastCount > 0 ? PACE.fast : PACE.slow;
    this.jobs.agents.ifDue(pace.agents);
    this.jobs.work.ifDue(pace.work);
    if (this.host.now() >= this.nextLeaseEnd) this.derive({});
  }

  protected stop(): void {
    super.stop();
    this.derived = null;
    this.settled();
  }

  private async load(side: Side): Promise<void> {
    const askedAt = (this.out[side] = this.host.now());
    if (side === "work") this.workAsked = askedAt;
    const board = side === "work" ? this.deps.fetchBoard?.() : undefined;
    try {
      const request = side === "agents" ? this.deps.fetchAgents : this.deps.fetchWork;
      const body = await withTimeLimit(this.host, LIMIT_MS, request);
      if (side === "agents") {
        const list = listOf(body, "agents");
        const data = list.filter((r): r is AnyObj => r !== null && typeof r === "object");
        this.agentsAnswer = { data, askedAt, at: this.host.now() };
      } else {
        const list = listOf(body, "lanes");
        const at = this.host.now();
        const tasks = board && (await board);
        if (tasks) this.board = { boardError: tasks.error, boardAt: tasks.at };
        this.workAnswer = { data: this.readWork(joinWork(workFromLanes(list, at), tasks?.items ?? []), askedAt, at), askedAt, at };
      }
    } catch (e) {
      delete this.out[side];
      this.errors[side] = message(e);
      if (side === "work") this.workFailed = askedAt;
      // A claim that the clock ends now moves its agent, failing picture or not.
      this.show(side === "work" && !!this.work?.some((w) => endsBy(w, this.host.now())));
      return;
    }
    delete this.out[side];
    this.errors[side] = "";
    this.answered(side);
  }

  private readWork(items: WorkItem[], askedAt: number, at: number): WorkItem[] {
    const asked = new Set(this.workAnswer?.data.filter((w) => endsBy(w, askedAt)).map((w) => w.id));
    // Asked about its end and still claimed: from here on the server says when.
    return items.map((w) => (asked.has(w.id) && endsBy(w, at + REPEAT_MS) ? { ...w, leaseEndsAt: null } : w));
  }

  /** The list as far as the clock may change it: see the head of this file. */
  private onClock(work: WorkItem[], now: number): WorkItem[] {
    if (!work.some((w) => endsBy(w, now))) return work;
    return work.map((w) => {
      if (!endsBy(w, now)) return w;
      return endsBy(w, this.workFailed) ? expireWork([w], now)[0] : { ...w, leaseEndsAt: null };
    });
  }

  private askAboutEnds(now: number): void {
    if (!this.listening || !this.host.visible()) return;
    if (this.work?.some((w) => endsBy(w, now) && !endsBy(w, this.workAsked))) void this.jobs.work.rerun();
  }

  /** Show the new answer, or first ask the other side. */
  private answered(side: Side): void {
    // Answering again while the other side is still out: do not wait longer.
    const overdue = this.waiting.has(side);
    if (this.wouldMove(side)) this.unshown.add(side);
    else this.unshown.delete(side);
    const behind = [...this.unshown].find((s) => {
      // Behind: its answer is older, or a new enough request of its is still out.
      const other = OTHER[s];
      return this.comingFor(s) || this.askedAt(other) < this.askedAt(s);
    });
    // A hidden tab asks nothing: coming back asks both sides anyway.
    if (!behind || overdue || !this.listening) this.show();
    else if (this.host.visible()) this.ask(behind);
  }

  private wouldMove(side: Side): boolean {
    // With nothing on screen yet there is nothing to move.
    if (side === "agents") {
      if (!this.rows) return false;
      return states(applyPresenceOverrides(this.agentsAnswer!.data, this.overrides).agents) !== states(this.rows);
    }
    if (!this.work) return false;
    return holders(this.workAnswer!.data) !== holders(this.onClock(this.work, this.host.now()));
  }

  /** A side that never answered has nothing to disagree with. */
  private askedAt(side: Side): number {
    return (side === "agents" ? this.agentsAnswer : this.workAnswer)?.askedAt ?? Infinity;
  }

  /** A request of the other side, new enough for this one's answer, is out. */
  private comingFor(side: Side): boolean {
    return (this.out[OTHER[side]] ?? -Infinity) >= this.askedAt(side);
  }

  private ask(side: Side): void {
    this.waiting.add(side);
    if (!this.comingFor(side)) void this.jobs[OTHER[side]].rerun();
  }

  private show(clockDecides = false): void {
    if (this.agentsAnswer) {
      const applied = applyPresenceOverrides(this.agentsAnswer.data, this.overrides);
      this.rows = applied.agents;
      this.overrides = applied.overrides;
    }
    this.work = this.workAnswer?.data ?? null;
    this.derive({
      agentsError: this.errors.agents,
      workError: this.errors.work,
      agentsAt: this.agentsAnswer?.at ?? 0,
      workAt: this.workAnswer?.at ?? 0,
      ...this.board,
    }, clockDecides);
    this.settled();
  }

  /** Nothing is held back any more. */
  private settled(): void {
    this.unshown.clear();
    this.waiting.clear();
    for (const done of this.refreshed.splice(0)) done();
  }

  private derive(patch: Partial<LiveSnapshot>, clockDecides = false): void {
    const now = this.host.now();
    const prev = this.snapshot;
    this.askAboutEnds(now);
    const work = this.work && this.onClock(this.work, now);
    const agents = this.rows && deriveAgents(this.rows, work, now);
    let moves = prev.moves;
    if (this.derived && prev.agents && agents) {
      // A claim picture that is failing or just came back must not make anyone
      // walk, so then only changes in presence count.
      // A board that comes back brings claims that are not news.
      const boardBack = !!prev.boardError && patch.boardError === "";
      const workSteady = prev.work !== null && !prev.workError && !boardBack && (!patch.workError || clockDecides);
      const before = workSteady ? prev.agents : deriveAgents(this.derived, work, now);
      const made = movesBetween(before, agents, now, work).map((m) => ({ ...m, id: ++this.moveId }));
      if (made.length) moves = [...moves, ...made].slice(-MOVE_LIMIT);
    }
    this.derived = this.rows;
    // The ends already reached are asked about or decided.
    this.nextLeaseEnd = Math.min(
      Infinity,
      ...(this.work ?? []).map((w) => (w.leaseEndsAt !== null && w.leaseEndsAt > now ? w.leaseEndsAt : Infinity)),
    );
    this.publish({ ...prev, ...patch, agents, work, moves });
  }
}

const boardWork = new BoardSource(browserHost, openWork(browserHost, getBoard));

export const liveStore = new LiveStore({
  ...browserHost,
  fetchAgents: (signal) => getJSON("/api/agents", signal),
  fetchWork: (signal) => getLanes(signal),
  fetchBoard: () => boardWork.read(),
});

export function useLive(): LiveSnapshot {
  return useSyncExternalStore(liveStore.subscribe, liveStore.getSnapshot);
}

/** Poll faster while the calling component is mounted. */
export function useFastLive(): void {
  useEffect(() => liveStore.fast(), []);
}

export function refreshLive(): Promise<void> {
  return liveStore.refresh();
}

export function applyPresence(agent: string, presence: AnyObj): void {
  liveStore.applyPresence(agent, presence);
}
