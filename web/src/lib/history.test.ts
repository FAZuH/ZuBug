import { describe, expect, test } from "bun:test";

import { HistoryStore, finishedSince, spansOf } from "./history";
import type { LiveSnapshot } from "./live";
import { fakeHost, flush } from "./test-host";
import { claimedWork } from "./test-work";
import { workFromBoard, type ClaimSpan } from "./work";

const START = Date.parse("2026-12-23T12:00:00Z");
const MIN = 60_000;
const DAY = 24 * 60 * MIN;

const ended = (id: string, daysAgo: number) =>
  workFromBoard(
    {
      tasks: [{ message: { id, channel: "hunts/h", text: "Record the steps", labels: { "ended-by": "b", "ended-at": new Date(START - daysAgo * DAY).toISOString() }, task: { state: "completed" } } }],
      events: [],
    },
    START,
  )[0];

function setup(work: LiveSnapshot["work"] = []) {
  const clock = fakeHost(START);
  const listeners = new Set<() => void>();
  let snapshot: LiveSnapshot = { agents: [], work, noBoard: false, agentsError: "", workError: "", agentsAt: 0, workAt: work ? START : 0, moves: [] };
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
  const week = { items: [ended("5", 4)], error: "", calls: 0 };
  const store = new HistoryStore({
    ...clock.host,
    live,
    fetchWeek: async () => {
      week.calls++;
      return { items: week.items, error: week.error, at: START };
    },
  });
  const listen = async (days: 1 | 7 = 1) => {
    store.reach(days);
    const stop = store.subscribe(() => {});
    await flush();
    return stop;
  };
  const snap = () => store.getSnapshot();
  const ids = () => snap().spans?.map((s) => s.workId);
  return { clock, live, listeners, week, store, listen, snap, ids };
}

describe("HistoryStore", () => {
  test("the day view draws the claims of the live work, without a read of its own", async () => {
    const t = setup([ended("6", 0.5), claimedWork("#7", "a", START + 10 * MIN)]);
    await t.listen(1);
    expect([t.ids(), t.snap().at, t.week.calls]).toEqual([["#7", "#6"], START, 0]);
  });

  test("waits for the work before it shows claims", async () => {
    const t = setup(null);
    await t.listen();
    const before = t.snap().spans;
    t.live.set({ work: [ended("6", 0.5)], workAt: START });
    expect([before, t.ids()]).toEqual([null, ["#6"]]);
  });

  test("says why the work is missing", async () => {
    const t = setup(null);
    await t.listen();
    t.live.set({ workError: "502 from the board" });
    expect([t.snap().spans, t.snap().error]).toEqual([null, "502 from the board"]);
  });

  test("the week view adds older endings, once each", async () => {
    const t = setup([ended("6", 0.5)]);
    t.week.items = [ended("5", 4), ended("6", 0.5)];
    await t.listen(7);
    expect([t.ids(), t.snap().weekRead]).toEqual([["#5", "#6"], true]);
  });

  test("from one day to seven: the week is read at once", async () => {
    const t = setup();
    await t.listen(1);
    t.store.reach(7);
    await flush();
    expect([t.week.calls, t.ids()]).toEqual([1, ["#5"]]);
  });

  test("reads the week again only after some minutes", async () => {
    const t = setup();
    await t.listen(7);
    await t.clock.advance(4 * MIN);
    const early = t.week.calls;
    await t.clock.advance(2 * MIN);
    expect([early, t.week.calls]).toEqual([1, 2]);
  });

  test("says why the week is incomplete, and asks again after 30 s", async () => {
    const t = setup();
    t.week.items = [];
    t.week.error = "502 from the board";
    await t.listen(7);
    expect(t.snap().weekError).toBe("502 from the board");
    await t.clock.advance(30_000);
    expect(t.week.calls).toBe(2);
  });

  test("reads only while someone listens", async () => {
    const t = setup();
    const stop = await t.listen(7);
    stop();
    await t.clock.advance(20 * MIN);
    expect([t.week.calls, t.listeners.size, t.clock.timers()]).toEqual([1, 0, 0]);
  });

  test("nothing is read once the week view is gone", async () => {
    const t = setup();
    const leave = t.store.reach(7);
    t.store.subscribe(() => {});
    await flush();
    leave();
    await t.clock.advance(20 * MIN);
    expect(t.week.calls).toBe(1);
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
