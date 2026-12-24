import { describe, expect, test } from "bun:test";
import { gen, property } from "@anomaly/tear/pbt";
import { propTest } from "@anomaly/tear/pbt/bun";

import {
  AGENT_STATES,
  STATE_ORDER,
  TRANSITIONS,
  deriveAgents,
  movesBetween,
  needsYou,
  nextMoves,
  pathBetween,
  statusSentence,
  transition,
  type AgentStateId,
  type LiveAgent,
  type Step,
  type TransitionId,
} from "./agent-machine";
import { workFromLanes } from "./work";

const NOW = Date.parse("2026-12-23T12:00:00Z");

const presence = (agent: string, state: string, over: Record<string, unknown> = {}) => ({ agent, state, machine: "seedbox-1", session: "s1", project: "synthetic-demo", first_seen: "2026-12-23T10:00:00Z", last_seen: "2026-12-23T11:59:50Z", ...over });
const lanes = (...claims: [lane: string, agent: string, seconds: number][]) =>
  workFromLanes(
    claims.map(([lane, agent, seconds]) => ({ lane, display_state: "claimed", available: false, claim: { agent, machine: "seedbox-7" }, expires_in_seconds: seconds })),
    NOW,
  );
const HELD = lanes(["h/poc", "a", 3600]);
const derive = (row: Record<string, unknown>, work = lanes()) => deriveAgents([row], work, NOW)[0];

describe("the state table", () => {
  test.each([
    ["idle", false, "idle"],
    ["busy", false, "busy"],
    ["busy", true, "working"],
    ["idle", true, "holding"],
    ["paused", false, "paused"],
    ["paused", true, "paused"],
    ["offline", false, "offline"],
    ["offline", true, "offline"],
    ["sleeping", false, "offline"],
  ])("presence %s, holds work %p -> %s", (reported, holds, state) => {
    expect(derive(presence("a", reported), holds ? HELD : lanes()).state).toBe(state as AgentStateId);
  });

  test("a claim without presence is Working and does not report", () => {
    const [agent] = deriveAgents([], HELD, NOW);
    expect([agent.name, agent.state, agent.reports, agent.machine, agent.lastSeen]).toEqual(["a", "working", false, "seedbox-7", null]);
  });

  test("an unreadable row without a name counts as one broken offline agent", () => {
    const agents = deriveAgents([{ _raw: "{\"agent\": ", state: "offline" }], [], NOW);
    expect(agents.map((a) => [a.name, a.state, a.broken])).toEqual([["unreadable row 1", "offline", true]]);
  });

  test("a row with neither a name nor _raw is ignored", () => {
    expect(deriveAgents([{ state: "busy" }, { agent: "   " }, null, 4, []], [], NOW)).toEqual([]);
  });

  test("two claims are one agent, the lease that ends first at the front", () => {
    const [agent] = deriveAgents([presence("a", "busy")], lanes(["h/poc", "a", 3600], ["h/video", "a", 60]), NOW);
    expect(agent.work.map((w) => w.id)).toEqual(["h/video", "h/poc"]);
  });

  test("a claim whose lease is over no longer counts", () => {
    expect(deriveAgents([presence("a", "busy")], lanes(["h/poc", "a", 30]), NOW + 30_000)[0].state).toBe("busy");
  });

  test("before the work is loaded nobody holds anything", () => {
    expect(deriveAgents([presence("a", "busy")], null, NOW)[0].state).toBe("busy");
  });

  test("of two rows for one name the newer heartbeat wins", () => {
    const rows = [presence("a", "busy", { last_seen: "2026-12-23T11:00:00Z" }), presence("a", "idle")];
    expect(deriveAgents(rows, [], NOW).map((a) => a.state)).toEqual(["idle"]);
  });

  test.each([
    ["busy", false, "busy"],
    ["busy", true, "working"],
    ["idle", false, "idle"],
    ["idle", true, "holding"],
    [undefined, false, "idle"],
  ])("resume from paused_from %p, holds work %p -> %s", (from, holds, to) => {
    expect(derive(presence("a", "paused", { paused_from: from }), holds ? HELD : lanes()).resumeTo).toBe(to as AgentStateId);
  });

  test("stopped is a paused agent with stopped_at", () => {
    const at = { stopped_at: "2026-12-23T11:00:00Z" };
    expect([derive(presence("a", "paused", at)).stopped, derive(presence("a", "busy", at)).stopped]).toEqual([true, false]);
  });

  test("unreadable times are null", () => {
    const agent = derive(presence("a", "busy", { first_seen: 12, last_seen: "yesterday" }));
    expect([agent.firstSeen, agent.lastSeen]).toEqual([null, null]);
  });
});

const junk = gen.oneOf([gen.constant(null), gen.int({ min: -5, max: 5 }), gen.string({ maxLength: 8 }), gen.constantFrom("busy", "idle", "paused", "offline", "2026-12-23T11:00:00Z")]);
const agentName = gen.constantFrom("a", "b", "c", "", "  ", "調査-७");
const rowGen = gen.oneOf([
  junk,
  gen.record({ agent: gen.oneOf([agentName, junk]), state: junk, last_seen: junk, paused_from: junk, _raw: gen.option(gen.string({ maxLength: 4 })) }),
]);
const laneGen = gen.record({ lane: gen.constantFrom("h/poc", "h/video", "x", ""), display_state: gen.constantFrom("claimed", "working", "open", "blocked", "split", "odd"), expires_in_seconds: gen.option(gen.int({ min: -100, max: 100 })), claim: gen.option(gen.record({ agent: agentName, machine: junk })) });

propTest(
  "deriveAgents: any rows give each named agent exactly once and counts add up",
  property(gen.tuple(gen.array(rowGen, { maxLength: 10 }), gen.array(laneGen, { maxLength: 6 })), ([rows, work]) => {
    const items = workFromLanes(work, NOW);
    const agents = deriveAgents(rows, items, NOW);
    const names = agents.map((a) => a.name);
    const named = [...rows.flatMap((r) => (r !== null && typeof r === "object" && typeof r.agent === "string" && r.agent.trim() ? [r.agent] : [])), ...items.flatMap((w) => (w.holder ? [w.holder.agent] : []))];
    expect(new Set(names).size, "no-name-twice").toBe(names.length);
    expect(named.filter((n) => !names.includes(n)), "no-named-agent-lost").toEqual([]);
    const perState = STATE_ORDER.map((state) => agents.filter((a) => a.state === state).length);
    expect(perState.reduce((sum, n) => sum + n, 0), "counts-add-up").toBe(agents.length);
  }),
);

/** Where a walk ends; "gap" when two steps do not connect. */
function walk(start: AgentStateId | null, steps: Step[]): string {
  let at: string = start ?? "initial";
  for (const step of steps) {
    const t = transition(step.edge);
    const [from, to] = step.reverse ? [t.to, t.from] : [t.from, t.to];
    const connects = from === at || (from === "online" && at !== "offline");
    if (!connects || (step.reverse && !t.twoWay)) return "gap";
    at = to;
  }
  return at;
}

describe("pathBetween", () => {
  const pairs = [null, ...STATE_ORDER].flatMap((from) => STATE_ORDER.map((to) => [from, to] as const));
  const arrives = pairs.filter(([from]) => from !== "offline");

  test.each(arrives)("%s -> %s is connected and ends at the target", (from, to) => {
    expect(walk(from, pathBetween(from, to))).toBe(to);
  });

  test.each(STATE_ORDER.filter((s) => s !== "offline"))("offline -> %s is the heartbeat edge alone", (to) => {
    expect(pathBetween("offline", to)).toEqual([{ edge: "back", reverse: false }]);
  });

  test.each(STATE_ORDER)("%s -> itself is no walk", (state) => {
    expect(pathBetween(state, state)).toEqual([]);
  });

  test.each([
    ["working", "idle", ["finish", "stop"]],
    ["busy", "holding", ["claim", "stop-claimed"]],
    ["idle", "working", ["start", "claim"]],
    ["holding", "busy", ["start-claimed", "finish"]],
    ["holding", "idle", ["expire"]],
    ["holding", "offline", ["lost"]],
  ] as const)("%s -> %s takes the walk an agent really takes", (from, to, edges) => {
    expect(pathBetween(from, to).map((s) => s.edge)).toEqual([...edges]);
  });

  test("a new agent enters over first and walks on", () => {
    expect(pathBetween(null, "working").map((s) => s.edge)).toEqual(["first", "start", "claim"]);
  });

  test("paused has its own spoke per state, walked both ways", () => {
    expect([pathBetween("holding", "paused"), pathBetween("paused", "busy")]).toEqual([[{ edge: "pause-holding", reverse: false }], [{ edge: "pause-busy", reverse: true }]]);
  });

  test("the table has every edge once", () => {
    expect(TRANSITIONS.map((t) => t.id).sort()).toEqual(["back", "claim", "expire", "finish", "first", "lost", "pause-busy", "pause-holding", "pause-idle", "pause-working", "start", "start-claimed", "stop", "stop-claimed"]);
    expect(Object.keys(AGENT_STATES).sort()).toEqual([...STATE_ORDER].sort());
  });
});

describe("nextMoves", () => {
  test.each([
    ["idle", false, ["start", "pause-idle", "lost"]],
    ["busy", false, ["claim", "stop", "pause-busy", "lost"]],
    ["busy", true, ["finish", "stop-claimed", "pause-working", "lost"]],
    ["idle", true, ["start-claimed", "expire", "pause-holding", "lost"]],
    ["offline", false, ["back"]],
  ])("%s, holds work %p", (reported, holds, edges) => {
    expect(nextMoves(derive(presence("a", reported), holds ? HELD : lanes())).map((m) => m.edge)).toEqual(edges as TransitionId[]);
  });

  test("a paused agent can only resume to where it was, or be lost", () => {
    const moves = nextMoves(derive(presence("a", "paused", { paused_from: "busy" }), HELD));
    expect(moves.map((m) => [m.edge, m.reverse, m.to])).toEqual([["pause-working", true, "working"], ["lost", false, "offline"]]);
  });

  test("an agent without a readable heartbeat has no moves", () => {
    expect([nextMoves(deriveAgents([], HELD, NOW)[0]), nextMoves(derive({ agent: "a", _raw: "x" }))]).toEqual([[], []]);
  });
});

describe("movesBetween", () => {
  const at = (...rows: [string, string][]): LiveAgent[] => deriveAgents(rows.map(([n, s]) => presence(n, s)), [], NOW);

  test("reports a change and a newcomer, not the unchanged or the vanished", () => {
    expect(movesBetween(at(["a", "idle"], ["b", "busy"], ["gone", "busy"]), at(["a", "busy"], ["b", "busy"], ["new", "idle"]), NOW, [])).toEqual([
      { agent: "a", from: "idle", to: "busy", at: NOW, leaseEnded: false },
      { agent: "new", from: null, to: "idle", at: NOW, leaseEnded: false },
    ]);
  });
});

describe("statusSentence", () => {
  const agents = (...states: string[]) => deriveAgents(states.map((s, i) => presence("agent-" + i, s)), [], NOW);
  const ready = (n: number) => workFromLanes(Array.from({ length: n }, (_, i) => ({ lane: "h/poc-" + i, display_state: "open", available: true })), NOW);

  test("nobody and nothing", () => {
    expect(statusSentence([], [])).toBe("No agents online. No work is ready to claim.");
  });

  test("one of each", () => {
    expect(statusSentence(agents("busy"), ready(1))).toBe("1 agent online: 1 busy. 1 piece of work is ready to claim.");
  });

  test("counts online states in roster order and leaves offline out", () => {
    expect(statusSentence(agents("idle", "busy", "offline", "idle", "paused"), ready(5))).toBe("4 agents online: 1 busy, 2 idle, 1 paused. 5 pieces of work are ready to claim.");
  });

  test("without the work it only speaks of agents", () => {
    expect(statusSentence(agents("offline"), null)).toBe("No agents online.");
  });

  test("before the agents are loaded", () => {
    expect(statusSentence(null, null)).toBe("Loading agents.");
  });
});

describe("needsYou", () => {
  const work = [
    ...lanes(["h/away", "gone", 3600], ["h/soon", "resting", 600], ["h/fine", "resting", 3600], ["h/busy", "runner", 60], ["h/parked", "halted", 840], ["h/calm", "halted", 900]),
    ...workFromLanes([{ lane: "h/stuck", display_state: "blocked" }], NOW),
  ];
  const agents = deriveAgents([presence("gone", "offline"), presence("resting", "idle"), presence("runner", "busy"), presence("halted", "paused")], work, NOW);

  // A paused agent's short lease needs you; its longer one does not.
  test("lists offline holders, short leases of agents that are not running, then blocked work", () => {
    expect(needsYou(agents, work, NOW).map((n) => [n.kind, n.work.id])).toEqual([
      ["offline-holding", "h/away"],
      ["lease-ending", "h/soon"],
      ["lease-ending", "h/parked"],
      ["blocked", "h/stuck"],
    ]);
  });

  test("is empty before anything is loaded", () => {
    expect(needsYou(null, null, NOW)).toEqual([]);
  });
});

describe("needsYou: claims that ran out", () => {
  const HOUR = 3600;
  const ran = (lane: string, agent: string, secondsAgo?: number) => ({
    lane,
    display_state: "expired",
    claim: { agent },
    expires_in_seconds: secondsAgo === undefined ? undefined : -secondsAgo,
  });
  const work = workFromLanes(
    [
      ran("h/old", "a", 25 * HOUR),
      ran("h/hour", "a", HOUR),
      ran("h/timeless", "nobody-known"),
      ran("h/minute", "a", 60),
      ran("h/day", "a", 24 * HOUR),
      { lane: "h/blocked", display_state: "blocked" },
    ],
    NOW,
  );
  const agents = deriveAgents([{ agent: "a", state: "busy" }], work, NOW);

  // Older than a day stays in the work list only; an unknown time is shown.
  test("newest first, the last 24 hours, before blocked work", () => {
    expect(needsYou(agents, work, NOW).map((n) => [n.kind, n.work.id])).toEqual([
      ["lease-ended", "h/minute"],
      ["lease-ended", "h/hour"],
      ["lease-ended", "h/day"],
      ["lease-ended", "h/timeless"],
      ["blocked", "h/blocked"],
    ]);
  });

  test("names the agent when the list knows it, else null", () => {
    const items = needsYou(agents, work, NOW).filter((n) => n.kind === "lease-ended");
    expect(items.map((n) => n.agent?.name ?? null)).toEqual(["a", "a", "a", null]);
  });
});

describe("statusSentence while some work is missing", () => {
  test("does not say that none is ready", () => {
    expect(statusSentence([], [], true)).toBe("No agents online.");
  });

  test("still counts what is ready", () => {
    expect(statusSentence([], workFromLanes([{ lane: "h/poc", display_state: "open" }], NOW), true)).toBe("No agents online. 1 piece of work is ready to claim.");
  });
});
