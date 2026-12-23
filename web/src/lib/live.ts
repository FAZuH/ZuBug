// One shared poller for agents and work: the sidebar and the pages read the
// same snapshot, so they cannot disagree and nothing is fetched twice.
//
// The two are asked at different times. An answer that would move an agent is
// therefore held until the other side has answered a question asked no earlier,
// so that no state is shown that never was. Nothing waits for a side that
// fails, or past the next answer of the side that is waiting. Two rare gaps
// stay: a change while both requests are on their way, and a second open page,
// because the server repeats its last answer for work for up to 3 s.
import { useEffect, useSyncExternalStore } from "react";

import { deriveAgents, movesBetween, type AgentMove, type LiveAgent } from "./agent-machine";
import { applyPresenceOverrides, type PresenceOverride } from "./agents";
import { getJSON, getLanes, type AnyObj } from "./api";
import { Job, PollStore, browserHost, type PollHost } from "./poller";
import { expireWork, holders, workFromLanes, type WorkItem } from "./work";

export type { AgentMove, LiveAgent } from "./agent-machine";

export interface LiveSnapshot {
  agents: LiveAgent[] | null;
  work: WorkItem[] | null;
  agentsError: string;
  workError: string;
  /** Time of the last successful fetch, 0 before the first. */
  agentsAt: number;
  workAt: number;
  /** Newest last, at most 50; the first load makes none. */
  moves: AgentMove[];
}

export interface LiveDeps extends PollHost {
  fetchAgents(): Promise<unknown>;
  fetchWork(): Promise<unknown>;
}

const PACE = { fast: { agents: 5_000, work: 10_000 }, slow: { agents: 30_000, work: 60_000 } };
const MOVE_LIMIT = 50;

const EMPTY: LiveSnapshot = {
  agents: null,
  work: null,
  agentsError: "",
  workError: "",
  agentsAt: 0,
  workAt: 0,
  moves: [],
};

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
    try {
      if (side === "agents") {
        const list = listOf(await this.deps.fetchAgents(), "agents");
        const data = list.filter((r): r is AnyObj => r !== null && typeof r === "object");
        this.agentsAnswer = { data, askedAt, at: this.host.now() };
      } else {
        const list = listOf(await this.deps.fetchWork(), "lanes");
        const at = this.host.now();
        this.workAnswer = { data: workFromLanes(list, at), askedAt, at };
      }
    } catch (e) {
      delete this.out[side];
      this.errors[side] = message(e);
      this.show();
      return;
    }
    delete this.out[side];
    this.errors[side] = "";
    this.answered(side);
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
    return holders(this.workAnswer!.data) !== holders(expireWork(this.work, this.host.now()));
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

  private show(): void {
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
    });
    this.settled();
  }

  /** Nothing is held back any more. */
  private settled(): void {
    this.unshown.clear();
    this.waiting.clear();
    for (const done of this.refreshed.splice(0)) done();
  }

  private derive(patch: Partial<LiveSnapshot>): void {
    const now = this.host.now();
    const prev = this.snapshot;
    const work = this.work && expireWork(this.work, now);
    const agents = this.rows && deriveAgents(this.rows, work, now);
    let moves = prev.moves;
    if (this.derived && prev.agents && agents) {
      // A claim picture that is failing or just came back must not make anyone
      // walk, so then only changes in presence count.
      const workSteady = prev.work !== null && !prev.workError && !patch.workError;
      const before = workSteady ? prev.agents : deriveAgents(this.derived, work, now);
      const made = movesBetween(before, agents, now, work).map((m) => ({ ...m, id: ++this.moveId }));
      if (made.length) moves = [...moves, ...made].slice(-MOVE_LIMIT);
    }
    this.derived = this.rows;
    this.nextLeaseEnd = Math.min(Infinity, ...(work ?? []).map((w) => w.leaseEndsAt ?? Infinity));
    this.publish({ ...prev, ...patch, agents, work, moves });
  }
}

export const liveStore = new LiveStore({
  ...browserHost,
  fetchAgents: () => getJSON("/api/agents"),
  fetchWork: () => getLanes(),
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
