// Pixel art is only sharp when every cell covers the same whole number of
// device pixels, which a CSS length does not at 125% or 150% screen scaling.
import { useSyncExternalStore } from "react";

/**
 * The nearest length that is a whole number of device pixels, at least one.
 * A tie goes down, so a drawing never outgrows the box laid out for it.
 */
export function snap(px: number, dpr: number): number {
  const ratio = dpr > 0 ? dpr : 1;
  return Math.max(1, Math.ceil(px * ratio - 0.5)) / ratio;
}

/**
 * The size to draw a grid of `columns` x `rows` cells at, and the margin on
 * each side that keeps its layout box at `scale` CSS px per cell.
 */
export function pixelBox(columns: number, rows: number, scale: number, dpr: number) {
  const cell = snap(scale, dpr);
  const width = columns * cell;
  const height = rows * cell;
  return { width, height, marginX: (columns * scale - width) / 2, marginY: (rows * scale - height) / 2 };
}

const listeners = new Set<() => void>();
let query: MediaQueryList | null = null;

function disarm() {
  query?.removeEventListener("change", changed);
  query = null;
}

// A resolution query only matches one ratio, so each change needs a new one.
function arm() {
  disarm();
  query = window.matchMedia(`(resolution: ${window.devicePixelRatio}dppx)`);
  query.addEventListener("change", changed);
}

function changed() {
  arm();
  for (const listener of listeners) listener();
}

function subscribe(listener: () => void) {
  listeners.add(listener);
  if (query === null) arm();
  return () => {
    listeners.delete(listener);
    if (listeners.size === 0) disarm();
  };
}

/** The screen's scale: it changes with zoom and between monitors. */
export function useDevicePixelRatio(): number {
  return useSyncExternalStore(subscribe, () => window.devicePixelRatio || 1);
}
