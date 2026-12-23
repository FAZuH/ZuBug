import { describe, expect, test } from "bun:test";

import { HistoryStore, finishedSince, spansOf } from "./history";
import type { LiveSnapshot } from "./live";
import { fakeHost, flush } from "./test-host";
import { workFromLanes, type ClaimSpan } from "./work";

function setup(work: LiveSnapshot["work"] = []) {
  const clock = fakeHost();
  const listeners = new Set<() => void>();
  let snapshot: LiveSnapshot = { agents: [], work, agentsError: "", workError: "", agentsAt: 0, workAt: 0, moves: [] };
  const live = {
    subscribe: (fn: () => void) => {
      listeners.add(fn);
      return () => listeners.delete(fn);
    },
    getSnapshot: () => snapshot,
    set(patch: Partial<LiveSnapshot>) {
      snapshot = { ...snapshot, ...patch };
      for (const fn of listeners) fn();
    },
  };
  const server = { calls: 0, fail: "", events: [{ ts: "2026-12-23T11:00:00Z", event: "lane_done", data: { lane: "h/poc", agent: "a" } }] };
  const store = new HistoryStore({
    ...clock.host,
    live,
    fetchEvents: async () => {
      server.calls++;
      if (server.fail) throw new Error(server.fail);
      return { events: server.events };
    },
  });
  const listen = async () => {
    const stop = store.subscribe(() => {});
    await flush();
    return stop;
  };
  return { clock, live, listeners, server, store, listen };
}

const claimed = () => workFromLanes([{ lane: "h/video", display_state: "claimed", claim: { agent: "a" }, expires_in_seconds: 600 }], Date.parse("2026-12-23T12:00:00Z"));

describe("HistoryStore", () => {
  test("derives spans and remembers when", async () => {
    const t = setup();
    await t.listen();
    expect([t.store.getSnapshot().spans?.map((s) => s.outcome), t.store.getSnapshot().at]).toEqual([["done"], t.clock.now()]);
  });

  test("waits for the work list before judging what is still held", async () => {
    const t = setup(null);
    await t.listen();
    expect(t.store.getSnapshot().spans).toBeNull();
    t.live.set({ work: claimed() });
    // The held claim has no logged start, so it counts as the oldest.
    expect(t.store.getSnapshot().spans?.map((s) => s.outcome)).toEqual(["open", "done"]);
  });

  test("shows the logged claims when the work cannot be loaded", async () => {
    const t = setup(null);
    await t.listen();
    t.live.set({ workError: "upstream unavailable" });
    expect(t.store.getSnapshot().spans?.length).toBe(1);
  });

  test("polls every 30s and only while someone listens", async () => {
    const t = setup();
    const stop = await t.listen();
    await t.clock.advance(60_000);
    expect(t.server.calls).toBe(3);
    stop();
    await t.clock.advance(300_000);
    expect([t.server.calls, t.listeners.size]).toEqual([3, 0]);
  });

  test("fetches again shortly after who holds what changes", async () => {
    const t = setup();
    await t.listen();
    t.live.set({ work: claimed() });
    await t.clock.advance(1_000);
    expect(t.server.calls).toBe(2);
  });

  test("an unchanged work list does not trigger a fetch", async () => {
    const t = setup(claimed());
    await t.listen();
    t.live.set({ work: claimed() });
    await t.clock.advance(5_000);
    expect(t.server.calls).toBe(1);
  });

  test.each([
    ["busy", "working", 2],
    ["holding", "idle", 2],
    ["idle", "busy", 1],
  ] as const)("a move %s -> %s: %i fetches", async (from, to, calls) => {
    const t = setup();
    await t.listen();
    t.live.set({ moves: [{ id: 1, agent: "a", from, to, at: 0, leaseEnded: false }] });
    await t.clock.advance(1_000);
    expect(t.server.calls).toBe(calls);
  });

  test("a failure keeps the spans and sets the error", async () => {
    const t = setup();
    await t.listen();
    t.server.fail = "database error";
    await t.clock.advance(30_000);
    expect([t.store.getSnapshot().spans?.length, t.store.getSnapshot().error]).toEqual([1, "database error"]);
  });
});

describe("span helpers", () => {
  const span = (agent: string, outcome: ClaimSpan["outcome"], end: number | null): ClaimSpan => ({ agent, workId: "h/poc", kind: "poc", hunt: "h", start: 0, end, outcome, note: "" });
  const spans = [span("a", "done", 10), span("b", "done", 30), span("a", "blocked", 40), span("a", "open", null)];

  test("finishedSince counts only done claims that ended at or after the time", () => {
    expect(finishedSince(spans, 30)).toEqual([spans[1]]);
  });

  test("spansOf keeps one agent's claims", () => {
    expect(spansOf(spans, "a")).toEqual([spans[0], spans[2], spans[3]]);
  });

  test("both accept spans that are not loaded", () => {
    expect([finishedSince(null, 0), spansOf(null, "a")]).toEqual([[], []]);
  });
});
