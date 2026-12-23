// Before the first agent: one grey bug walks the loop, so the chart explains
// itself. It stands in Idle with reduced motion.
import { useEffect, useRef } from "react";

import { Bug } from "@/components/bug";
import { pathBetween, type AgentStateId } from "@/lib/agent-machine";
import { useDevicePixelRatio } from "@/lib/device-pixels";
import { useReducedMotion } from "@/lib/use-media";
import { keyframes, walkRoute, type Point } from "@/lib/walk";

import { onPixel } from "./chart-crisp";
import type { ChartLayout } from "./chart-layout";

const NAME = "example-bug";
const ROUND: AgentStateId[] = ["idle", "busy", "working", "holding", "idle"];
const REST_MS = 1_600;
const SCALE = 4;

/** Where the example stands in a cell: where the first real bug would. */
const stand = (layout: ChartLayout, state: AgentStateId, dpr: number): Point => ({
  x: onPixel(layout.cells[state].x + 11, dpr) + 5.5 * SCALE,
  y: onPixel(layout.cells[state].y + (layout.compact ? 44 : 55), dpr) + 5 * SCALE,
});

/** One lap as two animations: the way, and the direction it looks in. */
function lap(layout: ChartLayout, dpr: number) {
  const home = stand(layout, "idle", dpr);
  const way: { time: number; x: number; y: number; angle: number }[] = [{ time: 0, ...home, angle: 0 }];
  let time = 0;
  for (let i = 1; i < ROUND.length; i++) {
    time += REST_MS;
    way.push({ time, ...stand(layout, ROUND[i - 1], dpr), angle: 0 });
    const [from, to] = [stand(layout, ROUND[i - 1], dpr), stand(layout, ROUND[i], dpr)];
    const route = walkRoute(layout, from, pathBetween(ROUND[i - 1], ROUND[i]), to);
    const walk = keyframes(route);
    // Slower than a real move: there is nothing to hurry for.
    const duration = walk.duration * 1.4;
    for (const f of walk.frames) way.push({ time: time + f.offset * duration, x: f.x, y: f.y, angle: f.angle });
    time += duration;
  }
  return { duration: time, way, home };
}

export function ExampleBug({ layout }: { layout: ChartLayout }) {
  const body = useRef<HTMLDivElement>(null);
  const sprite = useRef<HTMLSpanElement>(null);
  const reduced = useReducedMotion();
  const dpr = useDevicePixelRatio();
  const home = stand(layout, "idle", dpr);

  useEffect(() => {
    if (reduced || !body.current || !sprite.current) return;
    const { duration, way } = lap(layout, dpr);
    const timing = { duration, iterations: Infinity };
    const moves = body.current.animate(
      way.map((f) => ({ offset: f.time / duration, transform: `translate(${f.x - home.x}px, ${f.y - home.y}px)` })),
      timing,
    );
    const turns = sprite.current.animate(
      way.map((f) => ({ offset: f.time / duration, rotate: f.angle + "deg" })),
      timing,
    );
    return () => {
      moves.cancel();
      turns.cancel();
    };
  }, [layout, reduced, dpr, home.x, home.y]);

  return (
    <div
      ref={body}
      aria-hidden="true"
      className={"pointer-events-none absolute z-20 " + (reduced ? "" : "chart-walker")}
      style={{ left: home.x - 5.5 * SCALE, top: home.y - 5 * SCALE }}
    >
      <span ref={sprite} className="block opacity-70" style={{ transformOrigin: `${5.5 * SCALE}px ${5.5 * SCALE}px` }}>
        {/* The offline colour: it is nobody. */}
        <Bug name={NAME} state="offline" scale={SCALE} still={reduced} walking={!reduced} />
      </span>
      <span className="absolute top-full left-0 mt-1 border border-zinc-600 bg-zinc-900 px-1 font-pixel text-[11px] leading-[14px] text-muted-foreground">
        Example
      </span>
    </div>
  );
}
