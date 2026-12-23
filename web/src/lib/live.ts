// One shared poller for agents and work: the sidebar and the pages read the
// same snapshot, so they cannot disagree and nothing is fetched twice.
import { useEffect, useSyncExternalStore } from "react";

import { deriveAgents, movesBetween, type AgentMove, type LiveAgent } from "./agent-machine";
import { applyPresenceOverrides, type PresenceOverride } from "./agents";
import { getJSON, getLanes, type AnyObj } from "./api";
import { Job, PollStore, browserHost, type PollHost } from "./poller";
import { expireWork, workFromLanes, type WorkItem } from "./work";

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

/** The list inside a response body; anything else counts as a failed fetch. */
function listOf(body: unknown, key: string): unknown[] {
  const list = (body as AnyObj | null)?.[key];
  if (!Array.isArray(list)) throw new Error("unexpected response: no " + key + " list");
  return list;
}

export class LiveStore extends PollStore<LiveSnapshot> {
  private readonly agentsJob: Job;
  private readonly workJob: Job;
  /** Presence rows as the server sent them. */
  private rows: AnyObj[] | null = null;
  /** The rows with pending command results applied. */
  private shown: AnyObj[] | null = null;
  /** The rows behind the last derivation; null makes the next one silent. */
  private derived: AnyObj[] | null = null;
  private overrides: PresenceOverride[] = [];
  private fetched: WorkItem[] | null = null;
  private nextLeaseEnd = Infinity;
  private fastCount = 0;
  private moveId = 0;

  constructor(private readonly deps: LiveDeps) {
    super(deps, EMPTY);
    this.agentsJob = new Job(deps, () => this.loadAgents());
    this.workJob = new Job(deps, () => this.loadWork());
  }

  /** Raise the pace until the returned function is called. */
  fast(): () => void {
    this.fastCount++;
    if (this.listening && this.host.visible()) this.poll();
    return () => {
      this.fastCount--;
    };
  }

  /** Resolves once both lists hold data newer than this call. */
  refresh(): Promise<void> {
    if (!this.host.visible()) return Promise.resolve();
    return Promise.all([this.agentsJob.rerun(), this.workJob.rerun()]).then(() => undefined);
  }

  /** Show a command's returned presence until the server row moves. */
  applyPresence(agent: string, presence: AnyObj): void {
    const row = this.rows?.find((r) => r.agent === agent);
    if (!this.rows || !row) return;
    const override = { agent, before: JSON.stringify(row), after: presence };
    this.overrides = [...this.overrides.filter((o) => o.agent !== agent), override];
    this.shown = applyPresenceOverrides(this.rows, this.overrides).agents;
    this.derive({});
  }

  protected catchUp(): Promise<void> {
    return Promise.all([this.agentsJob.run(), this.workJob.run()]).then(() => undefined);
  }

  protected poll(): void {
    const pace = this.fastCount > 0 ? PACE.fast : PACE.slow;
    this.agentsJob.ifDue(pace.agents);
    this.workJob.ifDue(pace.work);
    if (this.host.now() >= this.nextLeaseEnd) this.derive({});
  }

  protected stop(): void {
    super.stop();
    this.derived = null;
  }

  private async loadAgents(): Promise<void> {
    try {
      const list = listOf(await this.deps.fetchAgents(), "agents");
      this.rows = list.filter((r): r is AnyObj => r !== null && typeof r === "object");
      const applied = applyPresenceOverrides(this.rows, this.overrides);
      this.shown = applied.agents;
      this.overrides = applied.overrides;
      this.derive({ agentsError: "", agentsAt: this.host.now() });
    } catch (e) {
      this.derive({ agentsError: message(e) });
    }
  }

  private async loadWork(): Promise<void> {
    try {
      const list = listOf(await this.deps.fetchWork(), "lanes");
      const at = this.host.now();
      this.fetched = workFromLanes(list, at);
      this.derive({ workError: "", workAt: at });
    } catch (e) {
      this.derive({ workError: message(e) });
    }
  }

  private derive(patch: Partial<LiveSnapshot>): void {
    const now = this.host.now();
    const prev = this.snapshot;
    const work = this.fetched && expireWork(this.fetched, now);
    const agents = this.shown && deriveAgents(this.shown, work, now);
    let moves = prev.moves;
    if (this.derived && prev.agents && agents) {
      // A claim picture that is failing or just came back must not make anyone
      // walk, so then only changes in presence count.
      const workSteady = prev.work !== null && !prev.workError && !patch.workError;
      const before = workSteady ? prev.agents : deriveAgents(this.derived, work, now);
      const made = movesBetween(before, agents, now).map((m) => ({ ...m, id: ++this.moveId }));
      if (made.length) moves = [...moves, ...made].slice(-MOVE_LIMIT);
    }
    this.derived = this.shown;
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
