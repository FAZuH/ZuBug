import { describe, expect, test } from "bun:test";

import { HistoryStore, finishedSince, spansOf } from "./history";
import type { LiveSnapshot } from "./live";
import { fakeHost, flush } from "./test-host";
import { workFromBoard, workFromLanes, type ClaimSpan } from "./work";

const START = Date.parse("2026-12-23T12:00:00Z");
const MIN = 60_000;
const DAY = 24 * 60 * MIN;

/** One logged result; each names its own work, so each loaded event is one span. */
const done = (seq: number, at: number) => ({ seq, ts: new Date(at).toISOString(), event: "lane_done", data: { lane: "h/poc-" + seq, agent: "a" } });

/** `count` events, `every` ms apart, the newest a minute before `end`. */
const log = (count: number, every: number, first = 1, end = START) =>
  Array.from({ length: count }, (_, i) => done(first + i, end - MIN - (count - 1 - i) * every));

function setup(work: LiveSnapshot["work"] = [], events: object[] = log(1, MIN)) {
  const clock = fakeHost(START);
  const listeners = new Set<() => void>();
  let snapshot: LiveSnapshot = { agents: [], work, agentsError: "", workError: "", boardError: "", boardAt: 0, agentsAt: 0, workAt: 0, moves: [] };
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
  const server = {
    calls: 0,
    /** The limit of each request. */
    asked: [] as number[],
    fail: "",
    /** true: answers wait until `release`; "forever": they never come. */
    hold: false as boolean | "forever",
    signals: [] as AbortSignal[],
    events: events as object[],
  };
  const waiting: (() => void)[] = [];
  const store = new HistoryStore({
    ...clock.host,
    live,
    // Like the server: newest first, at most `limit`, as things were when asked.
    fetchEvents: async (limit, signal) => {
      server.calls++;
      server.asked.push(limit);
      server.signals.push(signal);
      const failure = server.fail;
      const events = structuredClone([...server.events].reverse().slice(0, limit));
      if (server.hold) await new Promise<void>((send) => server.hold === true && waiting.push(send));
      if (failure) throw new Error(failure);
      return { events, total: server.events.length };
    },
  });
  const snap = () => store.getSnapshot();
  const listen = async () => {
    const stop = store.subscribe(() => {});
    await flush();
    return stop;
  };
  const release = async () => {
    server.hold = false;
    for (const send of waiting.splice(0)) send();
    await flush();
  };
  const nextPoll = () => clock.advance(30_000);
  /** How many different events the spans come from. */
  const loaded = () => new Set(snap().spans?.map((s) => s.workId)).size;
  return { clock, live, listeners, server, store, listen, release, nextPoll, snap, loaded };
}

const claimed = () => workFromLanes([{ lane: "h/video", display_state: "claimed", claim: { agent: "a" }, expires_in_seconds: 600 }], START);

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

describe("loading once, then what is new", () => {
  test("1000 first, then the newest 100, merged without doubles", async () => {
    const t = setup([], log(300, MIN));
    await t.listen();
    t.server.events.push(...log(3, 1000, 301, START + 2 * MIN));
    await t.nextPoll();
    await t.nextPoll();
    expect([t.server.asked, t.snap().spans?.length, t.loaded()]).toEqual([[1000, 100, 100], 303, 303]);
  });

  test("a full answer with nothing in common: something is missing, load again", async () => {
    const t = setup([], log(300, MIN));
    await t.listen();
    t.server.events.push(...log(150, 100, 301, START + 2 * MIN));
    await t.nextPoll();
    expect([t.server.asked, t.loaded()]).toEqual([[1000, 100, 1000], 450]);
  });

  test("a full answer with one event in common is enough", async () => {
    const t = setup([], log(300, MIN));
    await t.listen();
    t.server.events.push(...log(99, 100, 301, START + 2 * MIN));
    await t.nextPoll();
    expect([t.server.asked, t.loaded()]).toEqual([[1000, 100], 399]);
  });

  test("a full first answer that reaches a day back is enough", async () => {
    const t = setup([], log(1500, 2 * MIN));
    await t.listen();
    expect([t.server.asked, t.loaded(), t.snap().from]).toEqual([[1000], 1000, START - MIN - 999 * 2 * MIN]);
  });

  test("a full first answer inside the day: ask for 5000", async () => {
    const t = setup([], log(1500, 1000));
    await t.listen();
    expect([t.server.asked, t.loaded(), t.snap().from]).toEqual([[1000, 5000], 1500, 0]);
  });

  test("never more than 5000, even when they do not reach", async () => {
    const t = setup([], log(6000, 1000));
    await t.listen();
    await t.nextPoll();
    expect([t.server.asked, t.loaded(), t.snap().from]).toEqual([[1000, 5000, 100], 5000, START - MIN - 4999 * 1000]);
  });

  test("the oldest go first, and `from` moves with them", async () => {
    const t = setup([], log(6000, 1000));
    await t.listen();
    t.server.events.push(...log(50, 100, 6001, START + 2 * MIN));
    await t.nextPoll();
    expect([t.loaded(), t.snap().from]).toEqual([5000, START - MIN - 4949 * 1000]);
  });

  test("seven days: 5000 at once", async () => {
    const t = setup([], log(1500, 2 * MIN));
    t.store.reach(7);
    await t.listen();
    expect([t.server.asked, t.loaded(), t.snap().from]).toEqual([[5000], 1500, 0]);
  });

  test("from one day to seven: 5000 at once, and only once", async () => {
    const t = setup([], log(1500, 2 * MIN));
    await t.listen();
    t.store.reach(7);
    await flush();
    await t.nextPoll();
    expect([t.server.asked, t.loaded(), t.snap().from]).toEqual([[1000, 5000, 100], 1500, 0]);
  });

  test("seven days are already there: nothing more is asked", async () => {
    const t = setup([], log(300, MIN));
    await t.listen();
    t.store.reach(7);
    await flush();
    expect([t.server.asked, t.snap().from]).toEqual([[1000], 0]);
  });

  test("seven days wanted during a request: it follows right after", async () => {
    const t = setup([], log(1500, 2 * MIN));
    await t.listen();
    t.server.hold = true;
    await t.nextPoll();
    t.store.reach(7);
    await t.release();
    expect([t.server.asked, t.loaded()]).toEqual([[1000, 100, 5000], 1500]);
  });

  test("back to one day: nothing is thrown away and nothing is asked", async () => {
    const t = setup([], log(1500, 2 * MIN));
    await t.listen();
    const leave = t.store.reach(7);
    await flush();
    leave();
    t.store.reach(7)();
    await flush();
    expect([t.server.asked, t.loaded()]).toEqual([[1000, 5000], 1500]);
  });

  test("the widest need that is mounted counts", async () => {
    const t = setup([], log(1500, 4 * MIN));
    const first = t.store.reach(7);
    const second = t.store.reach(7);
    t.store.reach(1);
    await t.listen();
    first();
    // A gap makes it load from scratch, as far back as is wanted now.
    t.server.events.push(...log(150, 100, 1501, START + 2 * MIN));
    await t.nextPoll();
    second();
    t.server.events.push(...log(150, 100, 1651, START + 3 * MIN));
    await t.nextPoll();
    expect(t.server.asked).toEqual([5000, 100, 5000, 100, 1000]);
  });

  test("a failure keeps what is loaded, and the next request goes on from there", async () => {
    const t = setup([], log(300, MIN));
    await t.listen();
    const from = t.snap().from;
    t.server.events.push(...log(3, 1000, 301, START + 2 * MIN));
    t.server.fail = "database error";
    await t.nextPoll();
    expect([t.snap().error, t.loaded(), t.snap().from]).toEqual(["database error", 300, from]);
    t.server.fail = "";
    await t.nextPoll();
    expect([t.snap().error, t.loaded(), t.server.asked]).toEqual(["", 303, [1000, 100, 100]]);
  });

  test("a failed reload after a gap is not papered over", async () => {
    const t = setup([], log(300, MIN));
    await t.listen();
    t.server.events.push(...log(150, 100, 301, START + 2 * MIN));
    let allow = 1;
    const events = t.server.events;
    // The 100 are answered, the reload that follows fails.
    Object.defineProperty(t.server, "fail", { get: () => (allow-- > 0 ? "" : "database error"), configurable: true });
    await t.nextPoll();
    expect([t.snap().error, t.loaded()]).toEqual(["database error", 300]);
    Object.defineProperty(t.server, "fail", { value: "", writable: true });
    await t.nextPoll();
    expect([t.loaded(), t.server.asked, events.length]).toEqual([450, [1000, 100, 1000, 100, 1000], 450]);
  });

  test("a failure while reaching further keeps the day and tries again", async () => {
    const t = setup([], log(1500, 2 * MIN));
    await t.listen();
    t.server.fail = "database error";
    t.store.reach(7);
    await flush();
    expect([t.loaded(), t.snap().error, t.snap().from]).toEqual([1000, "database error", START - MIN - 999 * 2 * MIN]);
    t.server.fail = "";
    await t.nextPoll();
    expect([t.loaded(), t.server.asked]).toEqual([1500, [1000, 5000, 5000]]);
  });

  test("rows without a seq cannot be merged: load from scratch each time", async () => {
    const t = setup([], log(300, MIN).map(({ seq: _, ...row }) => row));
    await t.listen();
    await t.nextPoll();
    await t.nextPoll();
    expect([t.server.asked, t.snap().spans?.length]).toEqual([[1000, 1000, 1000], 300]);
  });

  test("a row without a seq among the new ones: load from scratch", async () => {
    const t = setup([], log(300, MIN));
    await t.listen();
    const { seq: _, ...row } = done(301, START);
    t.server.events.push(row);
    await t.nextPoll();
    expect([t.server.asked, t.loaded()]).toEqual([[1000, 100, 1000], 301]);
  });
});

describe("a request that never answers", () => {
  test("is cancelled after 30 s, keeps the spans and says so", async () => {
    const t = setup();
    await t.listen();
    t.server.hold = "forever";
    await t.nextPoll();
    await t.clock.advance(29_500);
    expect([t.snap().error, t.server.signals[1].aborted]).toEqual(["", false]);
    await t.clock.advance(500);
    expect([t.snap().error, t.server.signals[1].aborted, t.loaded()]).toEqual(["No answer from the server for 30 seconds.", true, 1]);
  });

  test("the next poll asks again", async () => {
    const t = setup();
    await t.listen();
    t.server.hold = "forever";
    await t.nextPoll();
    t.server.hold = false;
    await t.clock.advance(31_000);
    expect([t.server.calls, t.snap().error]).toEqual([3, ""]);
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

describe("HistoryStore with a board", () => {
  const ended = (id: string, daysAgo: number) =>
    workFromBoard(
      {
        tasks: [{ message: { id, channel: "hunts/h", text: "Record the steps", labels: { "ended-by": "b", "ended-at": new Date(START - daysAgo * DAY).toISOString() }, task: { state: "completed" } } }],
        events: [],
      },
      START,
    )[0];

  function withBoard(work: LiveSnapshot["work"] = []) {
    const clock = fakeHost(START);
    const week = { items: [ended("5", 4)], error: "", at: START, calls: 0 };
    const snapshot: LiveSnapshot = { agents: [], work, agentsError: "", workError: "", boardError: "", boardAt: 0, agentsAt: 0, workAt: 0, moves: [] };
    const store = new HistoryStore({
      ...clock.host,
      live: { subscribe: () => () => {}, getSnapshot: () => snapshot },
      fetchEvents: async () => ({ events: [] }),
      fetchWeek: async () => {
        week.calls++;
        return { items: week.items, error: week.error, at: week.at };
      },
    });
    const listen = async (days: 1 | 7) => {
      store.reach(days);
      store.subscribe(() => {});
      await flush();
    };
    const ids = () => store.getSnapshot().spans?.map((s) => s.workId);
    return { clock, week, store, listen, ids };
  }

  test("the day view does not ask for the week", async () => {
    const t = withBoard();
    await t.listen(1);
    expect(t.week.calls).toBe(0);
  });

  test("the week view adds older endings, once each", async () => {
    const t = withBoard([ended("6", 0.5)]);
    t.week.items = [ended("5", 4), ended("6", 0.5)];
    await t.listen(7);
    expect(t.ids()).toEqual(["#5", "#6"]);
  });

  test("reads the week again only after some minutes", async () => {
    const t = withBoard();
    await t.listen(7);
    await t.clock.advance(4 * MIN);
    const early = t.week.calls;
    await t.clock.advance(2 * MIN);
    expect([early, t.week.calls]).toEqual([1, 2]);
  });

  test("says why the week is incomplete", async () => {
    const t = withBoard();
    t.week.items = [];
    t.week.error = "502 from the board";
    await t.listen(7);
    expect(t.store.getSnapshot().boardError).toBe("502 from the board");
  });
});
