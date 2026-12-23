// A ticking clock for ages and countdowns: one interval for the whole app,
// running only while someone reads it and the tab is visible.
import { useEffect, useState } from "react";

const listeners = new Set<(now: number) => void>();
let timer: ReturnType<typeof setInterval> | null = null;

function emit() {
  const now = Date.now();
  for (const listener of listeners) listener(now);
}

function sync() {
  const wanted = listeners.size > 0 && document.visibilityState === "visible";
  if (wanted && timer === null) {
    timer = setInterval(emit, 1000);
  } else if (!wanted && timer !== null) {
    clearInterval(timer);
    timer = null;
  }
}

function onVisibility() {
  sync();
  if (timer !== null) emit();
}

/** The current time, refreshed about every `ms` (whole seconds). */
export function useNow(ms = 1000): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    // Half a tick of slack, so timer jitter does not skip a whole beat.
    const listener = (t: number) => setNow((prev) => (t - prev >= ms - 500 ? t : prev));
    if (listeners.size === 0) document.addEventListener("visibilitychange", onVisibility);
    listeners.add(listener);
    sync();
    return () => {
      listeners.delete(listener);
      if (listeners.size === 0) document.removeEventListener("visibilitychange", onVisibility);
      sync();
    };
  }, [ms]);
  return now;
}
