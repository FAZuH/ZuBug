// The shared base of the live and history stores: one timer per store while
// someone listens, nothing while the tab is hidden, never two requests for the
// same thing in flight. The host is injected so tests need no DOM.

export interface PollHost {
  now(): number;
  visible(): boolean;
  /** Call `fn` every `ms`; returns the stop function. */
  every(ms: number, fn: () => void): () => void;
  /** Call `fn` when the tab is hidden or shown; returns the unsubscribe. */
  onVisibility(fn: () => void): () => void;
}

export const browserHost: PollHost = {
  now: () => Date.now(),
  visible: () => document.visibilityState === "visible",
  every: (ms, fn) => {
    const timer = setInterval(fn, ms);
    return () => clearInterval(timer);
  },
  onVisibility: (fn) => {
    document.addEventListener("visibilitychange", fn);
    return () => document.removeEventListener("visibilitychange", fn);
  },
};

const TICK_MS = 500;

/**
 * One request with a time limit: after `ms` without an answer it is cancelled
 * and fails, so that a dead connection cannot block its job for good.
 */
export function withTimeLimit<T>(host: PollHost, ms: number, request: (signal: AbortSignal) => Promise<T>): Promise<T> {
  const abort = new AbortController();
  const startedAt = host.now();
  return new Promise<T>((resolve, reject) => {
    const stop = host.every(TICK_MS, () => {
      if (host.now() - startedAt < ms) return;
      stop();
      reject(new Error("No answer from the server for " + ms / 1000 + " seconds."));
      abort.abort();
    });
    request(abort.signal).then(resolve, reject).finally(stop);
  });
}

/** One kind of request. `task` handles its own errors and never rejects. */
export class Job {
  private startedAt = -Infinity;
  private inflight: Promise<void> | null = null;
  private queued: Promise<void> | null = null;

  constructor(
    private readonly host: PollHost,
    private readonly task: () => Promise<void>,
  ) {}

  /** Start, or join the request already in flight. */
  run(): Promise<void> {
    if (this.inflight) return this.inflight;
    this.startedAt = this.host.now();
    this.inflight = this.task().finally(() => {
      this.inflight = null;
    });
    return this.inflight;
  }

  /** Data newer than this call: one more request after the one in flight. */
  rerun(): Promise<void> {
    if (!this.inflight) return this.run();
    this.queued ??= this.inflight.then(() => {
      this.queued = null;
      return this.host.visible() ? this.run() : undefined;
    });
    return this.queued;
  }

  ifDue(everyMs: number): void {
    if (this.host.now() - this.startedAt >= everyMs) void this.run();
  }
}

export abstract class PollStore<S> {
  private readonly listeners = new Set<() => void>();
  private teardown: (() => void)[] = [];

  constructor(
    protected readonly host: PollHost,
    protected snapshot: S,
  ) {}

  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    if (this.listeners.size === 1) this.start();
    return () => {
      if (this.listeners.delete(listener) && this.listeners.size === 0) this.stop();
    };
  };

  getSnapshot = (): S => this.snapshot;

  protected publish(snapshot: S): void {
    this.snapshot = snapshot;
    for (const listener of this.listeners) listener();
  }

  protected get listening(): boolean {
    return this.listeners.size > 0;
  }

  protected start(): void {
    this.teardown = [
      this.host.every(TICK_MS, () => {
        if (this.host.visible()) this.poll();
      }),
      this.host.onVisibility(() => {
        if (this.host.visible()) void this.catchUp();
      }),
    ];
    if (this.host.visible()) void this.catchUp();
  }

  protected stop(): void {
    for (const undo of this.teardown) undo();
    this.teardown = [];
  }

  /** Start whatever is due. */
  protected abstract poll(): void;
  /** Fetch everything now, joining requests already in flight. */
  protected abstract catchUp(): Promise<void>;
}
