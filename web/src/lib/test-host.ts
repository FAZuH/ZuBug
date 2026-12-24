// Test support for the pollers: a clock, timers and tab visibility that move
// only when a test says so.
import type { PollHost } from "./poller";

/** Let settled fetch promises run their callbacks. */
export function flush(): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, 0));
}

export function fakeHost(start = Date.parse("2026-12-23T12:00:00Z")) {
  let now = start;
  let visible = true;
  const timers = new Set<() => void>();
  const watchers = new Set<() => void>();
  const host: PollHost = {
    now: () => now,
    visible: () => visible,
    // The stores tick every 500ms, which is what `advance` steps by.
    every: (_ms, fn) => {
      timers.add(fn);
      return () => timers.delete(fn);
    },
    onVisibility: (fn) => {
      watchers.add(fn);
      return () => watchers.delete(fn);
    },
  };
  return {
    host,
    now: () => now,
    timers: () => timers.size,
    async advance(ms: number) {
      for (let passed = 0; passed < ms; passed += 500) {
        now += 500;
        for (const tick of [...timers]) tick();
        await flush();
      }
    },
    async show(next: boolean) {
      visible = next;
      for (const watcher of [...watchers]) watcher();
      await flush();
    },
  };
}
