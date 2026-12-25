// Keeps the last good value of a load while the same key loads again.
import { useRef } from "react";

import type { Load } from "./use-load";

/** A refresh of the same key never blanks what the page already shows. */
export function useLastGood<T>(key: string, load: Load<T>): T | null {
  const last = useRef<{ key: string; data: T } | null>(null);
  if (load.status === "ok") {
    last.current = { key, data: load.data };
    return load.data;
  }
  if (load.status === "loading" && last.current?.key === key) return last.current.data;
  return null;
}
