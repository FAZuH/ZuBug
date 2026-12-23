// Makes the bugs walk. The chart renders every bug at its new place; this moves
// it there from where it stood, with Web Animations on `transform` alone, and
// takes the animation away again when the bug has arrived.
import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";

import type { AgentStateId } from "@/lib/agent-machine";
import type { AgentMove } from "@/lib/live";
import { useReducedMotion } from "@/lib/use-media";
import { keyframes, pointAt, retarget, shouldWalk, stepsOf, walkRoute, type Point } from "@/lib/walk";

import type { ChartLayout } from "./chart-layout";
import type { LitTrail } from "./chart-trails";

const SLIDE_MS = 200;
const HOP_MS = 160;
const LIT_MS = 6_000;

/** Where a bug stands now. `centre` is the middle of its sprite. */
export interface Stand {
  centre: Point;
  state: AgentStateId;
  lastSeen: number | null;
  scale: number;
}

interface Walking {
  route: Point[];
  duration: number;
  el: HTMLElement;
  to: Point;
  from: AgentStateId;
  animations: Animation[];
}

const reducedMotion = () => window.matchMedia("(prefers-reduced-motion: reduce)").matches;

const progress = (walk: Walking) => Number(walk.animations[0].currentTime ?? 0) / walk.duration;

function stop(walk: Walking) {
  for (const animation of walk.animations) animation.cancel();
  delete walk.el.dataset.walking;
}

function colour(el: Element, state: AgentStateId): string {
  return getComputedStyle(el).getPropertyValue("--state-" + state).trim();
}

/** Keeps the name tag of a walking bug inside the chart. */
function tagShift(tag: HTMLElement, x: number, width: number): number {
  const half = tag.offsetWidth / 2;
  return Math.max(half - x, Math.min(0, width - half - x));
}

/** Start the walk of one element along a route that ends at `to`. */
function start(
  el: HTMLElement,
  route: Point[],
  from: AgentStateId,
  state: AgentStateId,
  width: number,
  done: () => void,
): Walking {
  const { duration, frames } = keyframes(route);
  const to = route[route.length - 1];
  const timing = { duration, easing: "linear" };
  el.dataset.walking = "";
  const animations = [
    el.animate(
      frames.map((f) => ({ offset: f.offset, transform: `translate(${f.x - to.x}px, ${f.y - to.y}px)` })),
      timing,
    ),
  ];
  const sprite = el.querySelector<HTMLElement>("[data-sprite]");
  if (sprite) {
    animations.push(sprite.animate(frames.map((f) => ({ offset: f.offset, rotate: f.angle + "deg" })), timing));
    const bug = sprite.querySelector("svg");
    if (bug && from !== state) {
      animations.push(bug.animate([{ color: colour(el, from) }, { color: colour(el, state) }], timing));
    }
  }
  const tag = el.querySelector<HTMLElement>("[data-tag]");
  if (tag) {
    animations.push(tag.animate(frames.map((f) => ({ offset: f.offset, marginLeft: tagShift(tag, f.x, width) + "px" })), timing));
  }
  const walk = { route, duration, el, to, from, animations };
  animations[0].onfinish = () => {
    stop(walk);
    done();
  };
  return walk;
}

function slide(el: HTMLElement, from: Point, to: Point) {
  if (from.x === to.x && from.y === to.y) return;
  el.animate([{ transform: `translate(${from.x - to.x}px, ${from.y - to.y}px)` }, { transform: "translate(0, 0)" }], {
    duration: SLIDE_MS,
    easing: "ease-out",
  });
}

interface MotionInput {
  layout: ChartLayout | null;
  stands: Map<string, Stand>;
  moves: AgentMove[];
  /** When the agents on screen were fetched. */
  agentsAt: number;
}

export interface Motion {
  register: (name: string, el: HTMLElement | null) => void;
  lit: LitTrail[];
  /** Cells that got an agent without a walk to show it: reduced motion. */
  fresh: ReadonlySet<AgentStateId>;
}

export function useBugMotion({ layout, stands, moves, agentsAt }: MotionInput): Motion {
  const elements = useRef(new Map<string, HTMLElement>());
  const walks = useRef(new Map<string, Walking>());
  const before = useRef<{ stands: Map<string, Stand>; width: number; at: number } | null>(null);
  // Moves made before the chart was there are old news.
  const seen = useRef(moves.length ? moves[moves.length - 1].id : 0);
  const returnedAt = useRef(0);
  const [lit, setLit] = useState<(LitTrail & { until: number })[]>([]);
  const [fresh, setFresh] = useState<{ state: AgentStateId; until: number }[]>([]);

  const register = useCallback((name: string, el: HTMLElement | null) => {
    if (el) elements.current.set(name, el);
    else elements.current.delete(name);
  }, []);

  useEffect(() => {
    const onVisibility = () => {
      if (document.visibilityState === "visible") returnedAt.current = Date.now();
    };
    document.addEventListener("visibilitychange", onVisibility);
    return () => document.removeEventListener("visibilitychange", onVisibility);
  }, []);

  useLayoutEffect(() => {
    if (!layout) return;
    const old = before.current;
    before.current = { stands, width: layout.width, at: agentsAt };
    const news = moves.filter((m) => m.id > seen.current);
    if (news.length) seen.current = news[news.length - 1].id;
    if (!old) return;

    // One walk per agent: from where it was to where it is now.
    const byAgent = new Map<string, Pick<AgentMove, "from" | "to" | "leaseEnded">>();
    for (const move of news) {
      const first = byAgent.get(move.agent);
      byAgent.set(move.agent, {
        from: first ? first.from : move.from,
        to: move.to,
        leaseEnded: move.leaseEnded || first?.leaseEnded === true,
      });
    }
    const reduced = reducedMotion();
    const walk = shouldWalk({ reduced, moves: byAgent.size, since: old.at, returnedAt: returnedAt.current });
    const resized = old.width !== layout.width;

    if (byAgent.size) {
      const until = Date.now() + LIT_MS;
      const trails = [...byAgent].flatMap(([name, m]) =>
        stepsOf(m).map((step) => ({ key: name + step.edge + news[0].id, edge: step.edge, until })),
      );
      setLit((list) => [...list.filter((t) => t.until > Date.now()), ...trails]);
      if (reduced) {
        setFresh((list) => [...list.filter((f) => f.until > Date.now()), ...[...byAgent.values()].map((m) => ({ state: m.to, until }))]);
      }
    }

    for (const [name, running] of walks.current) {
      if (!stands.has(name)) {
        stop(running);
        walks.current.delete(name);
      }
    }

    for (const [name, stand] of stands) {
      const el = elements.current.get(name);
      const move = byAgent.get(name);
      const running = walks.current.get(name);
      const was = old.stands.get(name);
      const here = running ? pointAt(running.route, progress(running)) : (was?.centre ?? (move?.from === null ? layout.initial : undefined));
      const end = () => walks.current.delete(name);
      const go = (route: Point[], from: AgentStateId) => {
        if (running) stop(running);
        walks.current.set(name, start(el!, route, from, stand.state, layout.width, end));
      };
      const drop = () => {
        if (!running) return;
        stop(running);
        walks.current.delete(name);
      };

      if (!el || resized || reduced) {
        drop();
      } else if (move) {
        if (walk && here) {
          go(walkRoute(layout, here, stepsOf(move), stand.centre), move.from ?? "idle");
        } else {
          drop();
          if (here) slide(el, here, stand.centre);
        }
      } else if (running) {
        // The place shifted, or the button was rebuilt: go on to where it is now.
        if (running.el !== el || running.to.x !== stand.centre.x || running.to.y !== stand.centre.y) {
          go(retarget(running.route, progress(running), stand.centre), running.from);
        }
      } else if (was) {
        // Only within a cell. Another state without a move is the picture being
        // completed (the work arrived after the agents): nobody went anywhere.
        if (was.state === stand.state) slide(el, was.centre, stand.centre);
        if (was.lastSeen !== null && stand.lastSeen !== null && stand.lastSeen > was.lastSeen && stand.state !== "offline") {
          el.querySelector<HTMLElement>("[data-sprite]")?.animate(
            [{ translate: "0 0" }, { translate: "0 -3px", offset: 0.5 }, { translate: "0 0" }],
            HOP_MS,
          );
        }
      }
    }
  }, [layout, stands, moves, agentsAt]);

  useEffect(() => () => walks.current.forEach(stop), []);

  // Turned on in the middle of a walk: every bug is at its place at once.
  const reducedNow = useReducedMotion();
  useLayoutEffect(() => {
    if (!reducedNow) return;
    walks.current.forEach(stop);
    walks.current.clear();
  }, [reducedNow]);

  // One timer takes away what has had its time.
  useEffect(() => {
    const next = Math.min(Infinity, ...lit.map((t) => t.until), ...fresh.map((f) => f.until));
    if (next === Infinity) return;
    const timer = setTimeout(
      () => {
        setLit((list) => list.filter((t) => t.until > Date.now()));
        setFresh((list) => list.filter((f) => f.until > Date.now()));
      },
      Math.max(0, next - Date.now()) + 50,
    );
    return () => clearTimeout(timer);
  }, [lit, fresh]);

  return { register, lit, fresh: new Set(fresh.map((f) => f.state)) };
}
