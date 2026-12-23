import type { CSSProperties } from "react";

import type { AgentStateId } from "@/lib/agent-machine";
import { SPRITE_COLUMNS, SPRITE_ROWS, hashName, spritePaths } from "@/lib/bug-sprite";
import { pixelBox, useDevicePixelRatio } from "@/lib/device-pixels";
import { cn } from "@/lib/utils";

interface BugProps {
  name: string;
  state: AgentStateId;
  /** CSS px per cell of the layout box; the drawing rounds to device pixels. */
  scale?: number;
  /** Move the legs whatever the state is. */
  walking?: boolean;
  /** No animation at all. */
  still?: boolean;
  className?: string;
}

/** The pixel bug of one agent. Decoration: the name and state go in text. */
export function Bug({ name, state, scale = 4, walking = false, still = false, className }: BugProps) {
  const paths = spritePaths(name);
  const moving = !still && (walking || state === "busy" || state === "working");
  const twitch = !still && !walking && state === "idle";
  const ghost = state === "offline";
  const hash = hashName(name);
  const box = pixelBox(SPRITE_COLUMNS, SPRITE_ROWS, scale, useDevicePixelRatio());
  // Each bug starts elsewhere in the cycle, so they never march in step.
  const style = {
    color: `var(--state-${state})`,
    "--bug-step-delay": -(hash % 640) + "ms",
    "--bug-twitch-delay": -(hash % 11000) + "ms",
    margin: `${box.marginY}px ${box.marginX}px`,
  } as CSSProperties;
  return (
    <svg
      width={box.width}
      height={box.height}
      viewBox={`0 0 ${SPRITE_COLUMNS} ${SPRITE_ROWS}`}
      fill="currentColor"
      shapeRendering="crispEdges"
      aria-hidden="true"
      focusable="false"
      className={cn("block shrink-0", moving && "bug-walk", twitch && "bug-twitch", className)}
      style={style}
    >
      <g opacity={0.7}>
        <path className="bug-legs-a" d={paths.legs[0]} />
        <path className="bug-legs-b" d={paths.legs[1]} />
      </g>
      {ghost ? (
        <>
          <path d={paths.outline} />
          <path d={paths.inner} opacity={0.2} />
        </>
      ) : (
        <>
          <path className="bug-antennae" d={paths.antennae} />
          <path d={paths.solid} />
          <path d={paths.shade} opacity={0.45} />
        </>
      )}
    </svg>
  );
}
