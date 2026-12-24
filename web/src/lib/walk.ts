// How a bug gets from one place of the chart to another: along the trails, in
// straight pieces, turning into the direction it walks. Pure.
import { pathBetween, type AgentStateId, type Step, type TransitionId } from "./agent-machine";

export interface Point {
  x: number;
  y: number;
}

export interface WalkEdge {
  ids: TransitionId[];
  points: Point[];
  /** A free line that leads to this end of the edge, past the cells. */
  corridor?: { at: "start" | "end"; y: number };
}

/** Walking speed, and the limits of one walk. */
const PX_PER_S = 260;
const MIN_MS = 700;
const MAX_MS = 2600;
/** More moves in one update only slide: a crowd walking is noise. */
export const MAX_WALKS = 8;

type Axis = "h" | "v" | null;

const axis = (a: Point, b: Point): Axis => (a.y === b.y ? "h" : a.x === b.x ? "v" : null);
const same = (a: Point, b: Point) => a.x === b.x && a.y === b.y;
const distance = (a: Point, b: Point) => Math.abs(b.x - a.x) + Math.abs(b.y - a.y);

/**
 * The corners between two points: leaving `a` along `out` and arriving at `b`
 * along `into` where that is given.
 */
function corners(a: Point, out: Axis, b: Point, into: Axis): Point[] {
  if (a.x === b.x || a.y === b.y) return [];
  if (out && into && out === into) {
    if (out === "h") {
      const x = Math.round((a.x + b.x) / 2);
      return [
        { x, y: a.y },
        { x, y: b.y },
      ];
    }
    const y = Math.round((a.y + b.y) / 2);
    return [
      { x: a.x, y },
      { x: b.x, y },
    ];
  }
  const horizontalLast = into ? into === "h" : out === "v";
  return [horizontalLast ? { x: a.x, y: b.y } : { x: b.x, y: a.y }];
}

/** No repeated points, and no corner where the way goes straight on. */
function simplify(points: Point[]): Point[] {
  const out: Point[] = [];
  for (const p of points) {
    const last = out[out.length - 1];
    if (last && same(last, p)) continue;
    const before = out[out.length - 2];
    const onward =
      before &&
      axis(before, last) === axis(last, p) &&
      (last.x - before.x) * (p.x - last.x) + (last.y - before.y) * (p.y - last.y) > 0;
    if (onward) out[out.length - 1] = p;
    else out.push(p);
  }
  return out;
}

/** The trails one move takes. */
export function stepsOf(move: { from: AgentStateId | null; to: AgentStateId; leaseEnded: boolean }): Step[] {
  const { from, to } = move;
  const via = (first: TransitionId, then: TransitionId): Step[] => [
    { edge: first, reverse: false },
    { edge: then, reverse: false },
  ];
  if (move.leaseEnded && from === "working" && to === "idle") return via("stop-claimed", "expire");
  if (move.leaseEnded && from === "holding" && to === "busy") return via("expire", "start");
  return pathBetween(from, to);
}

/** The polyline from where the bug stands, along the steps' trails, to `to`. */
export function walkRoute(layout: { edges: WalkEdge[] }, from: Point, steps: Step[], to: Point): Point[] {
  const route: Point[] = [from];
  let leaving: Axis = null;
  for (const step of steps) {
    const edge = layout.edges.find((e) => e.ids.includes(step.edge));
    if (!edge) continue;
    const points = step.reverse ? [...edge.points].reverse() : edge.points;
    const corridorAt = edge.corridor && (edge.corridor.at === "start") !== step.reverse ? "start" : "end";
    const at = route[route.length - 1];
    const first = points[0];
    if (edge.corridor && corridorAt === "start") {
      route.push({ x: at.x, y: edge.corridor.y }, { x: first.x, y: edge.corridor.y });
    } else {
      route.push(...corners(at, leaving, first, axis(first, points[1])));
    }
    route.push(...points);
    const end = points[points.length - 1];
    leaving = axis(points[points.length - 2], end);
    if (edge.corridor && corridorAt === "end") {
      route.push({ x: end.x, y: edge.corridor.y }, { x: to.x, y: edge.corridor.y });
      leaving = "h";
    }
  }
  const at = route[route.length - 1];
  route.push(...corners(at, leaving, to, null), to);
  return simplify(route);
}

export interface Frame {
  offset: number;
  x: number;
  y: number;
  /** 0 up, 90 right, 180 down, 270 left. */
  angle: number;
}

export interface Walk {
  duration: number;
  frames: Frame[];
}

const heading = (a: Point, b: Point) => (b.x > a.x ? 90 : b.x < a.x ? 270 : b.y > a.y ? 180 : 0);

function lengthOf(route: Point[]): number {
  return route.slice(1).reduce((sum, p, i) => sum + distance(route[i], p), 0);
}

/**
 * Animation frames of a route, offsets by distance. A corner has two frames at
 * one offset, so the turn takes no time and every angle stays a right one.
 */
export function keyframes(route: Point[]): Walk {
  const length = lengthOf(route);
  const duration = Math.round(Math.min(MAX_MS, Math.max(MIN_MS, (length / PX_PER_S) * 1000)));
  const start = route[0];
  if (length === 0) {
    return { duration, frames: [0, 1].map((offset) => ({ offset, x: start.x, y: start.y, angle: 0 })) };
  }
  const frames: Frame[] = [];
  let done = 0;
  for (let i = 1; i < route.length; i++) {
    const a = route[i - 1];
    const b = route[i];
    const angle = heading(a, b);
    frames.push({ offset: done / length, x: a.x, y: a.y, angle });
    done += distance(a, b);
    frames.push({ offset: done / length, x: b.x, y: b.y, angle });
  }
  const end = route[route.length - 1];
  frames.push({ offset: 1, x: end.x, y: end.y, angle: 0 });
  return { duration, frames };
}

/** Where a bug is after the fraction `t` of its walk. */
export function pointAt(route: Point[], t: number): Point {
  let left = lengthOf(route) * Math.min(1, Math.max(0, t));
  for (let i = 1; i < route.length; i++) {
    const a = route[i - 1];
    const b = route[i];
    const length = distance(a, b);
    if (left <= length) {
      const f = length ? left / length : 0;
      return { x: a.x + (b.x - a.x) * f, y: a.y + (b.y - a.y) * f };
    }
    left -= length;
  }
  return route[route.length - 1];
}

/** The rest of a walk, bent to a new destination. */
export function retarget(route: Point[], t: number, to: Point): Point[] {
  const goal = lengthOf(route) * Math.min(1, Math.max(0, t));
  let done = 0;
  const ahead: Point[] = [pointAt(route, t)];
  for (let i = 1; i < route.length - 1; i++) {
    done += distance(route[i - 1], route[i]);
    if (done > goal) ahead.push(route[i]);
  }
  const last = ahead[ahead.length - 1];
  // Set off the way the old last leg went.
  ahead.push(...corners(last, axis(last, route[route.length - 1]), to, null), to);
  return simplify(ahead);
}

/**
 * Whether the moves of one update are walked. `since` is when the data shown
 * before them was fetched, `returnedAt` when the tab last came back.
 */
export function shouldWalk(seen: { reduced: boolean; moves: number; since: number; returnedAt: number }): boolean {
  return !seen.reduced && seen.moves <= MAX_WALKS && seen.since > seen.returnedAt;
}
