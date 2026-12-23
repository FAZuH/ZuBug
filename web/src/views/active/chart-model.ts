// What the chart and the inspector show, worked out from the agents. Pure.
import {
  AGENT_STATES,
  STATE_ORDER,
  TRANSITIONS,
  nextMoves,
  type Actor,
  type AgentStateId,
  type LiveAgent,
  type NeedsYou,
  type TransitionId,
} from "@/lib/agent-machine";
import type { WorkItem } from "@/lib/work";

export const UNREADABLE = "unreadable record";
const DAY_MS = 24 * 3_600_000;

/** The agents as the page shows them: nameless unreadable rows are one ghost. */
export function shownAgents(agents: LiveAgent[]): LiveAgent[] {
  const nameless = (a: LiveAgent) => a.broken && /^unreadable row \d+$/.test(a.name);
  const first = agents.find(nameless);
  if (!first) return agents;
  return [...agents.filter((a) => !nameless(a)), { ...first, name: UNREADABLE }];
}

export interface Group {
  /** The agents that get a bug. */
  list: LiveAgent[];
  /** Offline for over a day: counted, not drawn. */
  older: number;
  total: number;
}

/** `keep` is drawn however long it has been gone. */
export function groupAgents(agents: LiveAgent[], now: number, keep?: string): Record<AgentStateId, Group> {
  const out = {} as Record<AgentStateId, Group>;
  for (const id of STATE_ORDER) {
    const here = agents.filter((a) => a.state === id);
    if (id !== "offline") {
      out[id] = { list: here, older: 0, total: here.length };
      continue;
    }
    const list = here
      .filter((a) => a.broken || a.name === keep || a.work.length > 0 || (a.lastSeen !== null && now - a.lastSeen <= DAY_MS))
      .sort((a, b) => (b.lastSeen ?? 0) - (a.lastSeen ?? 0));
    out[id] = { list, older: here.length - list.length, total: here.length };
  }
  return out;
}

/** The cell that offers Pause or Resume for this agent. */
export function buttonFor(agent: LiveAgent): AgentStateId | null {
  if (agent.broken || !agent.reports || agent.state === "offline") return null;
  return agent.state === "paused" ? (agent.resumeTo ?? "idle") : "paused";
}

export interface Highlight {
  /** Trails a selected agent can take; true: walked backwards. */
  march: Map<TransitionId, boolean>;
  bright: Set<TransitionId>;
  /** Everything else steps back. */
  dim: boolean;
}

export type Focused = { agent: LiveAgent } | { state: AgentStateId } | null;

export function highlight(selected: Focused, pointed: LiveAgent | null): Highlight {
  const march = new Map<TransitionId, boolean>();
  const bright = new Set<TransitionId>();
  if (selected && "agent" in selected) {
    for (const move of nextMoves(selected.agent)) march.set(move.edge, move.reverse);
  } else if (selected) {
    for (const t of TRANSITIONS) if (t.from === selected.state || t.to === selected.state) bright.add(t.id);
    // The heartbeat trails start and end at the border of Online, not at a cell.
    if (selected.state !== "offline") bright.add("lost");
    if (LOOP_STATES.includes(selected.state)) bright.add("back");
  }
  if (pointed) for (const move of nextMoves(pointed)) bright.add(move.edge);
  return { march, bright, dim: selected !== null };
}

const unit = (n: number, one: string) => n + " " + one + (n === 1 ? "" : "s");

/** A name in at most `max` characters. It loses its middle: the end is the ID. */
export function shortName(name: string, max: number): string {
  if (name.length <= max) return name;
  const tail = Math.max(1, Math.min(5, max - 2));
  return name.slice(0, Math.max(1, max - tail - 1)) + "…" + name.slice(-tail);
}

/** A duration in whole words, for screen readers and sentences. */
export function spokenDuration(ms: number): string {
  const s = Math.floor(Math.max(0, ms) / 1000);
  if (s < 60) return unit(s, "second");
  if (s < 3600) return unit(Math.floor(s / 60), "minute");
  if (s < 24 * 3600) {
    const minutes = Math.floor((s % 3600) / 60);
    return unit(Math.floor(s / 3600), "hour") + (minutes ? " " + unit(minutes, "minute") : "");
  }
  return unit(Math.floor(s / (24 * 3600)), "day");
}

/** The accessible name of one bug. */
export function spoken(agent: LiveAgent, now: number): string {
  if (agent.name === UNREADABLE) return "Unreadable record, Offline";
  const parts = [agent.name, AGENT_STATES[agent.state].label];
  if (agent.stopped) parts.push("stopped by you");
  if (!agent.reports) parts.push("sends no heartbeat");
  const [first, ...rest] = agent.work;
  if (first) {
    parts.push("holds " + first.title + (rest.length ? " and " + rest.length + " more" : ""));
    if (first.leaseEndsAt !== null) parts.push(spokenDuration(first.leaseEndsAt - now) + " left");
  }
  if (agent.lastSeen !== null && (!first || agent.state === "offline")) {
    parts.push("last heartbeat " + spokenDuration(now - agent.lastSeen) + " ago");
  }
  return parts.join(", ");
}

/** "poc · copperkettle": work in the little room beside a bug. */
export function workShort(item: WorkItem): string {
  const program = item.program.slice(item.program.lastIndexOf("/") + 1);
  return [item.kind, program].filter(Boolean).join(" · ") || item.title;
}

export interface Way {
  /** The state at the other end; null: several, or wherever it was. */
  state: AgentStateId | null;
  /** How that end is called. */
  name: string;
  /** What happens, in plain words. */
  text: string;
  who: Actor;
}

const LOOP_STATES: readonly AgentStateId[] = ["idle", "busy", "working", "holding"];
const way = (state: AgentStateId | null, text: string, who: Actor, name?: string): Way => ({
  state,
  name: name ?? (state ? AGENT_STATES[state].label : "Online"),
  text,
  who,
});

/** How agents get into a state. */
export function waysIn(id: AgentStateId): Way[] {
  if (id === "paused") return [way(null, "You pause it", "you", "any state online")];
  if (id === "offline") return [way(null, "No heartbeat arrives for 2 minutes", "clock")];
  const loop = TRANSITIONS.filter((t) => t.to === id).map((t) =>
    way(t.from === "initial" ? null : (t.from as AgentStateId), t.sentence, t.who, t.from === "initial" ? "new" : undefined),
  );
  return [...loop, way("paused", "You resume it", "you"), way("offline", "A heartbeat arrives again", "agent")];
}

/** How agents leave it. */
export function waysOut(id: AgentStateId): Way[] {
  if (id === "offline") return [way(null, "A heartbeat arrives again", "agent")];
  const silent = way("offline", "No heartbeat arrives for 2 minutes", "clock");
  if (id === "paused") return [way(null, "You resume it", "you", "where it was"), silent];
  const out = TRANSITIONS.filter((t) => t.from === id && LOOP_STATES.includes(id)).map((t) =>
    way(t.to as AgentStateId, t.sentence, t.who),
  );
  return [...out, silent];
}

const running = (item: NeedsYou) => item.kind === "lease-ended" && item.agent?.state === "busy";

/** A lease that ran out under a running agent: it is probably stuck. */
export function needsYouFirst(items: NeedsYou[]): NeedsYou[] {
  return [...items.filter(running), ...items.filter((i) => !running(i))];
}
