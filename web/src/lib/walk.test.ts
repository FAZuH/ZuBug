import { describe, expect, test } from "bun:test";
import { gen, property } from "@anomaly/tear/pbt";
import { propTest } from "@anomaly/tear/pbt/bun";

import { chartLayout } from "@/views/active/chart-layout";

import { pathBetween, type AgentStateId, type Step } from "./agent-machine";
import { MAX_WALKS, keyframes, pointAt, retarget, shouldWalk, stepsOf, walkRoute, type Point } from "./walk";

const STATES: AgentStateId[] = ["idle", "busy", "working", "holding", "paused", "offline"];
const layoutAt = (width: number) => chartLayout(width, { online: 7, ready: 5, finished: 9 });
const centre = (width: number, state: AgentStateId): Point => {
  const c = layoutAt(width).cells[state];
  return { x: c.x + 30, y: c.y + 40 };
};
const PAIRS = [358, 790, 1060].flatMap((width) =>
  STATES.flatMap((from) => STATES.filter((to) => to !== from).map((to) => ({ width, from, to }))),
);

const slanted = (route: Point[]) => route.slice(1).filter((q, i) => q.x !== route[i].x && q.y !== route[i].y);
const still = (route: Point[]) => route.slice(1).filter((q, i) => q.x === route[i].x && q.y === route[i].y);

/** How far along the route a point lies, searching from `after` on; -1 if never. */
function along(route: Point[], p: Point, after: number): number {
  let done = 0;
  for (let i = 1; i < route.length; i++) {
    const [a, b] = [route[i - 1], route[i]];
    const length = Math.abs(b.x - a.x) + Math.abs(b.y - a.y);
    const onX = p.x >= Math.min(a.x, b.x) && p.x <= Math.max(a.x, b.x);
    const onY = p.y >= Math.min(a.y, b.y) && p.y <= Math.max(a.y, b.y);
    const here = done + Math.abs(p.x - a.x) + Math.abs(p.y - a.y);
    if (onX && onY && here >= after) return here;
    done += length;
  }
  return -1;
}

/** The corners of the edges, in the order the steps walk them. */
function edgeStations(width: number, steps: Step[]): Point[] {
  const { edges } = layoutAt(width);
  return steps.flatMap((step) => {
    const points = edges.find((e) => e.ids.includes(step.edge))!.points;
    return step.reverse ? [...points].reverse() : points;
  });
}

function usesEdgesInOrder(route: Point[], stations: Point[]): boolean {
  let done = 0;
  return stations.every((p) => (done = along(route, p, done)) >= 0);
}

describe("walkRoute", () => {
  const routes = PAIRS.map((pair) => {
    const steps = pathBetween(pair.from, pair.to);
    const from = centre(pair.width, pair.from);
    const to = centre(pair.width, pair.to);
    return { ...pair, steps, from, to, route: walkRoute(layoutAt(pair.width), from, steps, to) };
  });
  const name = (r: (typeof routes)[number]) => r.width + " " + r.from + " to " + r.to;

  test("starts where the bug stands and ends at its new place", () => {
    const wrong = routes.filter((r) => {
      const [first, last] = [r.route[0], r.route[r.route.length - 1]];
      return first.x !== r.from.x || first.y !== r.from.y || last.x !== r.to.x || last.y !== r.to.y;
    });
    expect(wrong.map(name)).toEqual([]);
  });

  test("only ever goes up, down, left or right, and never stands still", () => {
    expect(routes.filter((r) => slanted(r.route).length || still(r.route).length).map(name)).toEqual([]);
  });

  test("walks the trails of the path, in order and in their direction", () => {
    const wrong = routes.filter((r) => !usesEdgesInOrder(r.route, edgeStations(r.width, r.steps)));
    expect(wrong.map(name)).toEqual([]);
  });

  test("a new agent sets out from the start dot and passes through Idle", () => {
    const layout = layoutAt(790);
    const to = centre(790, "working");
    const route = walkRoute(layout, layout.initial, pathBetween(null, "working"), to);
    expect([route[0], usesEdgesInOrder(route, edgeStations(790, pathBetween(null, "working")))]).toEqual([
      layout.initial,
      true,
    ]);
  });

  test("with no edges it still arrives at right angles", () => {
    const route = walkRoute(layoutAt(790), { x: 10, y: 10 }, [], { x: 40, y: 90 });
    expect([route[0], route[route.length - 1], slanted(route)]).toEqual([{ x: 10, y: 10 }, { x: 40, y: 90 }, []]);
  });
});

describe("keyframes", () => {
  const route = [
    { x: 0, y: 100 },
    { x: 0, y: 0 },
    { x: 100, y: 0 },
    { x: 100, y: 60 },
  ];
  const walk = keyframes(route);

  test("offsets rise from 0 to 1 by distance", () => {
    expect(walk.frames.map((f) => Math.round(f.offset * 260))).toEqual([0, 100, 100, 200, 200, 260, 260]);
  });

  test("the bug turns into its walking direction at the corners and ends facing up", () => {
    expect(walk.frames.map((f) => f.angle)).toEqual([0, 0, 90, 90, 180, 180, 0]);
  });

  test.each([
    [100, 700],
    [390, 1500],
    [4000, 2600],
  ])("%p px take %p ms", (length, ms) => {
    expect(keyframes([{ x: 0, y: 0 }, { x: length, y: 0 }]).duration).toBe(ms);
  });

  test("a route of one point gives frames that stay there", () => {
    const frames = keyframes([{ x: 5, y: 5 }]).frames;
    expect(frames.map((f) => [f.offset, f.x, f.y, f.angle])).toEqual([
      [0, 5, 5, 0],
      [1, 5, 5, 0],
    ]);
  });

  propTest(
    "any walk on the chart has offsets that never fall, from 0 to 1",
    property(
      gen.tuple(gen.int({ min: 320, max: 1600 }), gen.constantFrom(...STATES), gen.constantFrom(...STATES)),
      ([width, from, to]) => {
        const frames = keyframes(
          walkRoute(layoutAt(width), centre(width, from), pathBetween(from, to), centre(width, to)),
        ).frames;
        const offsets = frames.map((f) => f.offset);
        expect(offsets, "sorted").toEqual([...offsets].sort((a, b) => a - b));
        expect([offsets[0], offsets[offsets.length - 1]], "ends").toEqual([0, 1]);
      },
    ),
  );
});

describe("a second move during a walk", () => {
  const route = [
    { x: 0, y: 100 },
    { x: 0, y: 0 },
    { x: 100, y: 0 },
  ];

  test("starts from where the bug is at that moment", () => {
    expect(pointAt(route, 0.75)).toEqual({ x: 50, y: 0 });
  });

  test("pointAt stays on the route outside of 0 to 1", () => {
    expect([pointAt(route, -1), pointAt(route, 2)]).toEqual([route[0], route[2]]);
  });

  test("a place that moved keeps the rest of the way and ends at the new one", () => {
    expect(retarget(route, 0.25, { x: 120, y: 20 })).toEqual([
      { x: 0, y: 50 },
      { x: 0, y: 0 },
      { x: 120, y: 0 },
      { x: 120, y: 20 },
    ]);
  });
});

describe("shouldWalk", () => {
  const calm = { reduced: false, moves: 1, since: 2_000, returnedAt: 1_000 };

  test("a move seen while the page was watched is walked", () => {
    expect(shouldWalk(calm)).toBe(true);
  });

  test.each([
    ["with reduced motion", { reduced: true }],
    ["for more than " + MAX_WALKS + " moves at once", { moves: MAX_WALKS + 1 }],
    ["for what happened while the tab was hidden", { returnedAt: 3_000 }],
  ])("nobody walks %s", (_name, over) => {
    expect(shouldWalk({ ...calm, ...over })).toBe(false);
  });
});

describe("stepsOf", () => {
  const edges = (from: AgentStateId | null, to: AgentStateId, leaseEnded: boolean) =>
    stepsOf({ from, to, leaseEnded }).map((s) => s.edge);

  test("an agent whose lease ran out did not finish: it leaves Working through Holding", () => {
    expect(edges("working", "idle", true)).toEqual(["stop-claimed", "expire"]);
  });

  test("a holder whose lease ran out goes through Idle before it starts again", () => {
    expect(edges("holding", "busy", true)).toEqual(["expire", "start"]);
  });

  test("without a lease that ran out the shortest way counts", () => {
    expect(edges("working", "idle", false)).toEqual(["finish", "stop"]);
  });
});
