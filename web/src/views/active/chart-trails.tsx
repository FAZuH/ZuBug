// The dotted trails between the states, their arrowheads and the start dot.
import { memo, useId } from "react";

import type { TransitionEnd, TransitionId } from "@/lib/agent-machine";

import type { ChartEdge, ChartLayout, Point } from "./chart-layout";
import type { Highlight } from "./chart-model";

export interface LitTrail {
  /** Changes with every new walk, so the fade starts over. */
  key: string;
  edge: TransitionId;
}

const colourOf = (end: TransitionEnd | "loop") =>
  end === "loop" || end === "online" || end === "initial" ? "var(--state-idle)" : `var(--state-${end})`;

/** The trail leaves in the colour of its start and arrives in that of its end. */
function colours(edge: ChartEdge): [string, string] {
  if (edge.key === "lost") return ["var(--state-offline)", "var(--state-offline)"];
  if (edge.key === "back") return ["var(--state-offline)", colourOf("idle")];
  if (edge.key === "pause") return [colourOf("working"), colourOf("paused")];
  if (edge.key === "first") return [colourOf("idle"), colourOf("idle")];
  return [colourOf(edge.from), colourOf(edge.to)];
}

/** Four 2 px columns of 8, 6, 4 and 2 px: a pixel arrowhead with its tip at `q`. */
function arrow(p: Point, q: Point): string {
  const dx = Math.sign(q.x - p.x);
  const dy = Math.sign(q.y - p.y);
  return [0, 1, 2, 3]
    .map((i) => {
      const size = 8 - i * 2;
      return dx
        ? `M${q.x - dx * size} ${q.y - size / 2}h${dx * 2}v${size}h${-dx * 2}z`
        : `M${q.x - size / 2} ${q.y - dy * size}h${size}v${dy * 2}h${-size}z`;
    })
    .join("");
}

const line = (points: Point[]) => "M" + points.map((p) => p.x + " " + p.y).join("L");

interface TrailsProps {
  layout: ChartLayout;
  focus: Highlight;
  lit: LitTrail[];
}

export const Trails = memo(function Trails({ layout, focus, lit }: TrailsProps) {
  const id = useId();
  const { edges, initial } = layout;
  return (
    <svg
      width={layout.width}
      height={layout.height}
      aria-hidden="true"
      focusable="false"
      className="pointer-events-none absolute top-0 left-0 overflow-visible"
      shapeRendering="crispEdges"
    >
      <defs>
        {edges.map((edge) => {
          const [from, to] = colours(edge);
          const a = edge.points[0];
          const z = edge.points[edge.points.length - 1];
          return (
            <linearGradient
              key={edge.key}
              id={id + edge.key}
              gradientUnits="userSpaceOnUse"
              x1={a.x}
              y1={a.y}
              x2={z.x + 0.01}
              y2={z.y + 0.01}
            >
              <stop style={{ stopColor: from }} />
              <stop offset="1" style={{ stopColor: to }} />
            </linearGradient>
          );
        })}
      </defs>
      {edges.map((edge) => {
        const marching = edge.ids.find((i) => focus.march.has(i));
        const strong = marching !== undefined || edge.ids.some((i) => focus.bright.has(i));
        const [from, to] = colours(edge);
        const n = edge.points.length;
        return (
          <g key={edge.key} opacity={strong ? 1 : focus.dim ? 0.3 : 0.7}>
            <path
              d={line(edge.points)}
              fill="none"
              stroke={`url(#${id + edge.key})`}
              strokeWidth={2}
              strokeDasharray={strong ? "4 2" : "2 4"}
              className={
                marching !== undefined ? (focus.march.get(marching) ? "chart-march chart-march-back" : "chart-march") : undefined
              }
            />
            <path d={arrow(edge.points[n - 2], edge.points[n - 1])} style={{ fill: to }} />
            {edge.twoWay && <path d={arrow(edge.points[1], edge.points[0])} style={{ fill: from }} />}
          </g>
        );
      })}
      {lit.map((trail) => {
        const edge = edges.find((e) => e.ids.includes(trail.edge));
        return (
          edge && (
            <path
              key={trail.key}
              className="chart-lit"
              d={line(edge.points)}
              fill="none"
              stroke="#fafafa"
              strokeWidth={2}
              strokeDasharray="6 2"
            />
          )
        );
      })}
      <path d={`M${initial.x - 4} ${initial.y - 6}h8v2h2v8h-2v2h-8v-2h-2v-8h2z`} fill="#fafafa" opacity={focus.dim ? 0.4 : 1} />
    </svg>
  );
});
