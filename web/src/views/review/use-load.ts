import { useCallback, useEffect, useRef, useState } from "react";

import { isAbortError } from "@/lib/api";

export type Load<T> =
  | { status: "loading" }
  | { status: "ok"; data: T }
  | { status: "error"; error: string };

/** Runs `run` again whenever `key` changes; an old answer never replaces a newer one. */
export function useLoad<T>(key: string, run: (signal: AbortSignal) => Promise<T>): [Load<T>, () => void] {
  const [state, setState] = useState<{ key: string; load: Load<T> }>({ key, load: { status: "loading" } });
  const [tick, setTick] = useState(0);
  const runner = useRef(run);
  runner.current = run;
  useEffect(() => {
    const ctrl = new AbortController();
    setState({ key, load: { status: "loading" } });
    runner.current(ctrl.signal).then(
      (data) => !ctrl.signal.aborted && setState({ key, load: { status: "ok", data } }),
      (e) => !isAbortError(e) && !ctrl.signal.aborted && setState({ key, load: { status: "error", error: String(e) } }),
    );
    return () => ctrl.abort();
  }, [key, tick]);
  const retry = useCallback(() => setTick((t) => t + 1), []);
  return [state.key === key ? state.load : { status: "loading" }, retry];
}
