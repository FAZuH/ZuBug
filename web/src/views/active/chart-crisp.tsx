// Sharp pixel art at 125% screen scaling. A sprite or icon is only sharp when
// it starts on a device pixel: its box has to (the nudge), and the margin the
// kit puts around the drawing must not move it off again (the offsets).
import { useLayoutEffect, useState, type RefObject } from "react";

import { Bug } from "@/components/bug";
import { PixelIcon, type IconName } from "@/components/pixel-icon";
import type { AgentStateId } from "@/lib/agent-machine";
import { pixelBox, useDevicePixelRatio } from "@/lib/device-pixels";

/** The nearest CSS position that lies on a device pixel. */
export const onPixel = (v: number, dpr: number) => Math.round(v * dpr) / dpr;

/** What moves a drawing with this margin back onto the pixel grid. */
const offset = (margin: number, dpr: number) => onPixel(margin, dpr) - margin;

/**
 * How far something has to move to start on a device pixel, measured after
 * every render because anything above may have changed its height. It measures
 * a box that the result does not move: the element of the ref or its parent.
 * Measuring the moved box and subtracting never settles, as the browser rounds
 * offsets to 1/64 px.
 */
export function useDeviceNudge(ref: RefObject<HTMLElement | null>, of: "self" | "parent" = "self"): { left: number; top: number } {
  const dpr = useDevicePixelRatio();
  const [nudge, setNudge] = useState({ left: 0, top: 0 });
  useLayoutEffect(() => {
    const el = of === "parent" ? ref.current?.parentElement : ref.current;
    if (!el) return;
    const box = el.getBoundingClientRect();
    const off = (v: number) => Math.ceil(v * dpr - 0.01) / dpr - v;
    const left = off(box.left);
    const top = off(box.top + window.scrollY);
    if (Math.abs(left - nudge.left) > 0.01 || Math.abs(top - nudge.top) > 0.01) setNudge({ left, top });
  });
  return nudge;
}

/** A small bug in running text or a list; its wrapper must start on the grid. */
export function CrispBug({ name, state, scale, still = true }: { name: string; state: AgentStateId; scale: number; still?: boolean }) {
  const dpr = useDevicePixelRatio();
  const box = pixelBox(11, 10, scale, dpr);
  return (
    <span className="relative block" style={{ left: offset(box.marginX, dpr), top: offset(box.marginY, dpr) }}>
      <Bug name={name} state={state} scale={scale} still={still} />
    </span>
  );
}

export function CrispIcon({ name }: { name: IconName }) {
  const dpr = useDevicePixelRatio();
  // The same size PixelIcon draws its 9 x 9 grid at.
  const margin = (9 - (Math.max(1, Math.round(dpr)) / dpr) * 9) / 2;
  const move = offset(margin, dpr);
  return (
    <span aria-hidden="true" className="relative inline-block size-[9px] shrink-0 align-top leading-[0]" style={{ left: move, top: move }}>
      <PixelIcon name={name} />
    </span>
  );
}
