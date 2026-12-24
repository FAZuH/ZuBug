// The agent state machine behind /active: what each state means, how agents
// move between them, and how presence rows plus claimed work become states.
import type { AnyObj } from "./api";
import { plural } from "./format";
import { claimLive, type WorkItem } from "./work";

export type AgentStateId = "idle" | "busy" | "working" | "holding" | "paused" | "offline";

/** Order of the cells in the chart. */
export const STATE_ORDER: readonly AgentStateId[] = ["busy", "working", "holding", "idle", "paused", "offline"];
/** Order of agents in lists. */
export const ROSTER_ORDER: readonly AgentStateId[] = ["working", "holding", "busy", "idle", "paused", "offline"];

export const AGENT_STATES: Record<AgentStateId, { id: AgentStateId; label: string; means: string }> = {
  idle: { id: "idle", label: "Idle", means: "not running, holds no work" },
  busy: { id: "busy", label: "Busy", means: "running, holds no work" },
  working: { id: "working", label: "Working", means: "running on claimed work" },
  holding: { id: "holding", label: "Holding", means: "holds work, not running" },
  paused: { id: "paused", label: "Paused", means: "paused by you" },
  offline: { id: "offline", label: "Offline", means: "no heartbeat for 2 min" },
};

export interface LiveAgent {
  name: string;
  state: AgentStateId;
  machine: string;
  session: string;
  project: string;
  firstSeen: number | null;
  lastSeen: number | null;
  /** Live claims, the lease that ends first at index 0. */
  work: WorkItem[];
  stopped: boolean;
  /** Where Resume leads; null unless paused. */
  resumeTo: AgentStateId | null;
  /** false: a claim names this agent but it has never sent a heartbeat. */
  reports: boolean;
  /** true: the presence row could not be read. */
  broken: boolean;
}

export interface AgentMove {
  id: number;
  agent: string;
  /** null: a new agent. */
  from: AgentStateId | null;
  to: AgentStateId;
  at: number;
  /** A claim of this agent ran out in this change: it did not finish. */
  leaseEnded: boolean;
}

export type TransitionId =
  | "first"
  | "start"
  | "stop"
  | "claim"
  | "finish"
  | "stop-claimed"
  | "start-claimed"
  | "expire"
  | "pause-busy"
  | "pause-idle"
  | "pause-working"
  | "pause-holding"
  | "lost"
  | "back";

export type TransitionEnd = AgentStateId | "online" | "initial";
export type Actor = "agent" | "you" | "clock";

export interface Transition {
  id: TransitionId;
  from: TransitionEnd;
  to: TransitionEnd;
  label: string;
  who: Actor;
  twoWay: boolean;
  /** What happens, in plain words. */
  sentence: string;
}

function edge(
  id: TransitionId,
  from: TransitionEnd,
  to: TransitionEnd,
  label: string,
  who: Actor,
  sentence: string,
): Transition {
  return { id, from, to, label, who, twoWay: id.startsWith("pause-"), sentence };
}

export const TRANSITIONS: readonly Transition[] = [
  edge("first", "initial", "idle", "first heartbeat", "agent", "Sends its first heartbeat and shows up"),
  edge("start", "idle", "busy", "starts", "agent", "Starts running"),
  edge("stop", "busy", "idle", "stops", "agent", "Stops running"),
  edge("claim", "busy", "working", "claims work", "agent", "Claims work and starts on it"),
  edge("finish", "working", "busy", "finishes", "agent", "Finishes its work or gives it back, or the lease ends"),
  edge("stop-claimed", "working", "holding", "stops", "agent", "Stops running but keeps its work"),
  edge("start-claimed", "holding", "working", "starts", "agent", "Starts again on the work it holds"),
  edge("expire", "holding", "idle", "lease ends", "clock", "The lease ends and others can claim the work"),
  edge("pause-busy", "busy", "paused", "pause / resume", "you", "You pause it"),
  edge("pause-idle", "idle", "paused", "pause / resume", "you", "You pause it"),
  edge("pause-working", "working", "paused", "pause / resume", "you", "You pause it"),
  edge("pause-holding", "holding", "paused", "pause / resume", "you", "You pause it"),
  edge("lost", "online", "offline", "no heartbeat for 2 min", "clock", "No heartbeat arrives for 2 minutes"),
  edge("back", "offline", "online", "heartbeat", "agent", "A heartbeat arrives again"),
];

const BY_ID = new Map(TRANSITIONS.map((t) => [t.id, t]));

export function transition(id: TransitionId): Transition {
  return BY_ID.get(id)!;
}

type OnlineState = Exclude<AgentStateId, "paused" | "offline">;

const PAUSE_EDGE: Record<OnlineState, TransitionId> = {
  busy: "pause-busy",
  idle: "pause-idle",
  working: "pause-working",
  holding: "pause-holding",
};

// The loop an online agent runs, one way per edge. The first edge of each list
// wins a tie between equally short walks: the one an agent really takes.
const LOOP: Record<OnlineState, [TransitionId, OnlineState][]> = {
  idle: [["start", "busy"]],
  busy: [
    ["claim", "working"],
    ["stop", "idle"],
  ],
  working: [
    ["finish", "busy"],
    ["stop-claimed", "holding"],
  ],
  holding: [
    ["start-claimed", "working"],
    ["expire", "idle"],
  ],
};

export interface Step {
  edge: TransitionId;
  /** Walk the edge from its `to` end to its `from` end. */
  reverse: boolean;
}

const forward = (id: TransitionId): Step => ({ edge: id, reverse: false });

/** The shortest walk through the machine. */
export function pathBetween(from: AgentStateId | null, to: AgentStateId): Step[] {
  if (from === null) return [forward("first"), ...pathBetween("idle", to)];
  if (from === to) return [];
  if (to === "offline") return [forward("lost")];
  // The heartbeat edge leads to "online"; from there the bug goes to its cell.
  if (from === "offline") return [forward("back")];
  if (to === "paused") return [forward(PAUSE_EDGE[from as OnlineState])];
  if (from === "paused") return [{ edge: PAUSE_EDGE[to as OnlineState], reverse: true }];

  const queue: { at: OnlineState; path: Step[] }[] = [{ at: from, path: [] }];
  const seen = new Set<OnlineState>([from]);
  for (let i = 0; i < queue.length; i++) {
    for (const [id, next] of LOOP[queue[i].at]) {
      if (seen.has(next)) continue;
      const path = [...queue[i].path, forward(id)];
      if (next === to) return path;
      seen.add(next);
      queue.push({ at: next, path });
    }
  }
  return [];
}

export interface NextMove extends Step {
  to: TransitionEnd;
  who: Actor;
  sentence: string;
}

function move(id: TransitionId): NextMove {
  const t = transition(id);
  return { edge: id, reverse: false, to: t.to, who: t.who, sentence: t.sentence };
}

/** The transitions this agent can take now. */
export function nextMoves(agent: LiveAgent): NextMove[] {
  // Without a readable heartbeat there is nothing to predict or command.
  if (agent.broken || !agent.reports) return [];
  if (agent.state === "offline") return [move("back")];
  if (agent.state === "paused") {
    const to = (agent.resumeTo ?? "idle") as OnlineState;
    return [
      { edge: PAUSE_EDGE[to], reverse: true, to, who: "you", sentence: "You resume it" },
      move("lost"),
    ];
  }
  return [...LOOP[agent.state].map(([id]) => move(id)), move(PAUSE_EDGE[agent.state]), move("lost")];
}

/**
 * State changes between two derivations; agents that vanished make no move.
 * `work` is the list `after` comes from.
 */
export function movesBetween(
  before: LiveAgent[],
  after: LiveAgent[],
  at: number,
  work: WorkItem[] | null,
): Omit<AgentMove, "id">[] {
  const was = new Map(before.map((a) => [a.name, a]));
  const ranOut = new Set((work ?? []).filter((w) => w.lapsed).map((w) => w.id + "\n" + w.lapsed!.agent));
  const out: Omit<AgentMove, "id">[] = [];
  for (const agent of after) {
    const old = was.get(agent.name);
    const from = old?.state ?? null;
    if (from === agent.state) continue;
    const leaseEnded = old?.work.some((w) => ranOut.has(w.id + "\n" + agent.name)) ?? false;
    out.push({ agent: agent.name, from, to: agent.state, at, leaseEnded });
  }
  return out;
}

function text(v: unknown): string {
  return typeof v === "string" ? v : "";
}

function time(v: unknown): number | null {
  const t = Date.parse(text(v));
  return Number.isFinite(t) ? t : null;
}

function onlineState(running: boolean, holds: boolean): OnlineState {
  if (running) return holds ? "working" : "busy";
  return holds ? "holding" : "idle";
}

function agentFromRow(row: AnyObj, name: string, work: WorkItem[]): LiveAgent {
  const broken = row._raw !== undefined;
  const reported = broken ? "" : text(row.state);
  const holds = work.length > 0;
  const paused = reported === "paused";
  let state: AgentStateId = "offline";
  if (reported === "busy" || reported === "idle") state = onlineState(reported === "busy", holds);
  else if (paused) state = "paused";
  return {
    name,
    state,
    machine: text(row.machine),
    session: text(row.session),
    project: text(row.project),
    firstSeen: time(row.first_seen),
    lastSeen: time(row.last_seen),
    work,
    stopped: paused && text(row.stopped_at) !== "",
    resumeTo: paused ? onlineState(row.paused_from === "busy", holds) : null,
    reports: true,
    broken,
  };
}

/**
 * Every named agent exactly once: presence rows first, then agents only a
 * claim knows about. Rows come from other machines, so nothing is trusted.
 */
export function deriveAgents(presence: unknown, work: WorkItem[] | null, now: number): LiveAgent[] {
  const claims = new Map<string, WorkItem[]>();
  for (const item of work ?? []) {
    if (!claimLive(item, now)) continue;
    const list = claims.get(item.holder!.agent) ?? [];
    list.push(item);
    claims.set(item.holder!.agent, list);
  }
  for (const list of claims.values()) {
    list.sort((a, b) => (a.leaseEndsAt ?? Infinity) - (b.leaseEndsAt ?? Infinity) || a.id.localeCompare(b.id));
  }

  const rows = new Map<string, AnyObj>();
  let unreadable = 0;
  for (const raw of Array.isArray(presence) ? presence : []) {
    if (raw === null || typeof raw !== "object" || Array.isArray(raw)) continue;
    const row = raw as AnyObj;
    let name = text(row.agent);
    if (!name.trim()) {
      if (row._raw === undefined) continue;
      name = "unreadable row " + ++unreadable;
    }
    const seen = rows.get(name);
    if (!seen || (time(row.last_seen) ?? 0) >= (time(seen.last_seen) ?? 0)) rows.set(name, row);
  }

  const out = [...rows].map(([name, row]) => agentFromRow(row, name, claims.get(name) ?? []));
  for (const [name, held] of claims) {
    if (rows.has(name)) continue;
    out.push({
      name,
      state: "working",
      machine: held[0].holder!.machine,
      session: "",
      project: "",
      firstSeen: null,
      lastSeen: null,
      work: held,
      stopped: false,
      resumeTo: null,
      reports: false,
      broken: false,
    });
  }
  return out.sort((a, b) => a.name.localeCompare(b.name));
}

/** The page's one-line summary. `partial`: some work could not be read. */
export function statusSentence(agents: LiveAgent[] | null, work: WorkItem[] | null, partial = false): string {
  if (agents === null) return "Loading agents.";
  const online = agents.filter((a) => a.state !== "offline");
  const counts = ROSTER_ORDER.map((state) => ({ state, n: online.filter((a) => a.state === state).length }))
    .filter((c) => c.n > 0)
    .map((c) => c.n + " " + AGENT_STATES[c.state].label.toLowerCase());
  let out = online.length
    ? plural(online.length, "agent", "agents") + " online: " + counts.join(", ") + "."
    : "No agents online.";
  if (work !== null) {
    const ready = work.filter((w) => w.state === "ready").length;
    if (ready) out += " " + plural(ready, "piece of work is", "pieces of work are") + " ready to claim.";
    else if (!partial) out += " No work is ready to claim.";
  }
  return out;
}

export type NeedsYou =
  | { kind: "offline-holding"; agent: LiveAgent; work: WorkItem }
  | { kind: "lease-ending"; agent: LiveAgent; work: WorkItem }
  /** `agent` held it; null when the list does not know that agent. */
  | { kind: "lease-ended"; agent: LiveAgent | null; work: WorkItem }
  | { kind: "blocked"; work: WorkItem };

const ENDING_SOON_MS = 15 * 60_000;
/** Older leftovers stay in the work list and must not cry for ever. */
const ENDED_RECENTLY_MS = 24 * 3_600_000;

/**
 * What the operator should look at. Each held item appears once: under
 * "lease-ending" when its lease is short, else under "offline-holding".
 */
export function needsYou(agents: LiveAgent[] | null, work: WorkItem[] | null, now: number): NeedsYou[] {
  const offline: NeedsYou[] = [];
  const ending: Extract<NeedsYou, { kind: "lease-ending" }>[] = [];
  for (const agent of agents ?? []) {
    // Running agents are left out: they were warned and can renew. If they do
    // not, the claim shows up under "lease-ended".
    if (agent.state !== "offline" && agent.state !== "holding" && agent.state !== "paused") continue;
    for (const item of agent.work) {
      if (!claimLive(item, now)) continue;
      if (item.leaseEndsAt !== null && item.leaseEndsAt - now < ENDING_SOON_MS) {
        ending.push({ kind: "lease-ending", agent, work: item });
      } else if (agent.state === "offline") {
        offline.push({ kind: "offline-holding", agent, work: item });
      }
    }
  }
  ending.sort((a, b) => a.work.leaseEndsAt! - b.work.leaseEndsAt!);
  const byName = new Map((agents ?? []).map((a) => [a.name, a]));
  const ended: NeedsYou[] = (work ?? [])
    .filter((w) => w.lapsed && (w.lapsed.at === null || now - w.lapsed.at <= ENDED_RECENTLY_MS))
    // Newest first, an unknown time last.
    .sort((a, b) => (b.lapsed!.at ?? 0) - (a.lapsed!.at ?? 0))
    .map((w) => ({ kind: "lease-ended", agent: byName.get(w.lapsed!.agent) ?? null, work: w }));
  const blocked: NeedsYou[] = (work ?? [])
    .filter((w) => w.state === "blocked")
    .map((w) => ({ kind: "blocked", work: w }));
  return [...offline, ...ending, ...ended, ...blocked];
}
