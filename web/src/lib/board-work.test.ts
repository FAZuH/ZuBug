import { describe, expect, test } from "bun:test";
import { gen, property } from "@anomaly/tear/pbt";
import { propTest } from "@anomaly/tear/pbt/bun";

import { claimHistory, expireWork, threadHref, workFromBoard, type WorkItem } from "./work";

const NOW = Date.parse("2026-12-24T12:00:00Z");
const MIN = 60_000;
const at = (min: number) => new Date(NOW + min * MIN).toISOString();
const who = (name: string) => "zubug:user:hunt+" + name;
const OPERATOR = "zubug:user:hunt";

type Task = Record<string, unknown>;

/** One entry of `GET /board/api/tasks`, as the board answers it. */
function entry(id: string, task: Task = {}, labels: Record<string, string> = {}, text = "Record the steps") {
  return {
    message: {
      id,
      channel: "hunts/2026-12-24-example",
      text,
      createdAt: at(-90),
      labels: { hunt: "2026-12-24-example", program: "hackerone/example", kind: "poc-video", ...labels },
      task: { state: "ready", by: who("orchestrator-1"), needs: [] as string[], epoch: 0, claim: null, blocked: null, result: null, reason: null, ...task },
    },
    replies: 0,
    last: null,
  };
}

/** One event of `GET /board/api/events`; its message is as the board has it now. */
function event(type: string, min: number, of: ReturnType<typeof entry>, actor = who("hunter-1a2b"), payload: Task = {}) {
  return { cursor: "900", type, createdAt: at(min), actor: { id: actor, name: actor }, payload: { id: of.message.id, ...payload }, message: of.message };
}

const read = (tasks: unknown[], events: unknown[] = []) => workFromBoard({ tasks, events }, NOW);
const one = (task: ReturnType<typeof entry>, events: unknown[] = []) => read([task], events)[0];

const claimed = (min = 40, labels: Record<string, string> = {}) =>
  entry(
    "132",
    { state: "claimed", epoch: 1, claim: { actor: who("hunter-1a2b"), until: at(min) } },
    { "claimed-by": "hunter-1a2b", "claimed-at": at(-20), machine: "m1", progress: "halfway there", ...labels },
  );

describe("workFromBoard", () => {
  const blockedTask = (labels: Record<string, string> = {}, kind = "needs-account") =>
    entry("105", { state: "blocked", blocked: { kind, reason: "No second account" } }, { "blocked-by": "hunter-1a2b", ...labels });

  test("a blocked task says when the server reopens it", () => {
    expect(one(blockedTask({ "block-until": at(3 * 24 * 60) })).reopensAt).toBe(NOW + 3 * 24 * 60 * MIN);
  });

  test("the reopening time is on the reader's clock, not the board's", () => {
    // The board is 5 min ahead: its 12:10 is 12:05 here.
    expect(workFromBoard({ tasks: [blockedTask({ "block-until": at(10) })], events: [] }, NOW, 5 * MIN)[0].reopensAt).toBe(NOW + 5 * MIN);
  });

  test.each([
    ["says no end", blockedTask()],
    ["has an end that is not a time", blockedTask({ "block-until": "soon" })],
    ["is the board's safety hold, which never ends", blockedTask({ "block-until": at(60) }, "edited")],
    ["is ready again", entry("105", { state: "ready" }, { "block-until": at(60) })],
  ])("no reopening time for a task that %s", (_name, task) => {
    expect(one(task).reopensAt).toBeUndefined();
  });

  test("a claimed task names its holder, lease, note and thread", () => {
    const item = one(claimed(40, { priority: "high", focus: "api" }));
    expect(item).toMatchObject({
      id: "#132",
      hunt: "2026-12-24-example",
      program: "hackerone/example",
      kind: "poc-video",
      title: "Record the steps",
      state: "claimed",
      holder: { agent: "hunter-1a2b", machine: "m1" },
      leaseEndsAt: NOW + 40 * MIN,
      expiring: false,
      priority: "high",
      focus: "api",
      note: "halfway there",
      thread: "/board/c/hunts/2026-12-24-example?thread=132",
    });
  });

  test("a claim near its end is expiring", () => {
    expect(one(claimed(9)).expiring).toBe(true);
  });

  test("a claim still marked claimed after its end has run out", () => {
    const item = one(claimed(-3));
    expect([item.state, item.reason, item.holder, item.lapsed]).toEqual(["ready", "lease ended", null, { agent: "hunter-1a2b", at: NOW - 3 * MIN }]);
  });

  test("a ready task that still names a claimant had a lease run out, at the time of its expiry event", () => {
    const task = entry("7", { state: "ready" }, { "claimed-by": "hunter-1a2b", "claimed-at": at(-60) });
    expect(one(task, [event("task.expired", -12, task)]).lapsed).toEqual({ agent: "hunter-1a2b", at: NOW - 12 * MIN });
  });

  test("an expiry older than the claim that the task names says nothing about it", () => {
    const task = entry("7", { state: "ready" }, { "claimed-by": "hunter-1a2b", "claimed-at": at(-30) });
    expect(one(task, [event("task.expired", -45, task)]).lapsed).toEqual({ agent: "hunter-1a2b", at: null });
  });

  test("a waiting task names the open tasks it needs and not the ended ones", () => {
    const items = read([
      entry("1", { state: "claimed", claim: { actor: who("a"), until: at(9) } }, {}, "Build the environment\nsecond line"),
      entry("2", { state: "waiting", needs: ["1", "99"] }),
    ]);
    expect([items[1].state, items[1].waitsFor]).toEqual(["waiting", ["Build the environment"]]);
  });

  test("a blocked task says why and who got stuck", () => {
    const task = entry("4", { state: "blocked", blocked: { kind: "needs-account", reason: "no second account" } }, { "blocked-by": "hunter-9f", "claimed-at": at(-50) });
    const item = one(task, [event("task.blocked", -5, task, who("hunter-9f"))]);
    expect([item.state, item.note, item.stuck]).toEqual(["blocked", "needs-account: no second account", "hunter-9f"]);
  });

  test.each([
    ["completed", "done", { result: "F-1" }, "F-1"],
    ["failed", "failed", { reason: "target is gone" }, "target is gone"],
    ["canceled", "canceled", { reason: "duplicate of another" }, "duplicate of another"],
  ])("a %s task from the labels ends as %s, with its words", (state, shown, task, note) => {
    const item = one(entry("5", { state, ...task }, { "ended-by": "hunter-1a2b", "ended-at": at(-30), "ended-day": "2026-12-24" }));
    expect([item.state, item.note, item.ended]).toEqual([shown, note, { by: "hunter-1a2b", you: false, at: NOW - 30 * MIN }]);
  });

  test("an ending without labels, made on the board's page, is read from its event", () => {
    const task = entry("5", { state: "canceled", reason: "not in scope" });
    const items = read([], [event("task.canceled", -8, task, OPERATOR, { reason: "not in scope" })]);
    expect(items.map((i) => [i.state, i.note, i.ended])).toEqual([["canceled", "not in scope", { by: "", you: true, at: NOW - 8 * MIN }]]);
  });

  test("a failed task that was reopened is open work, not an ending", () => {
    const task = entry("5", { state: "ready" });
    expect(read([task], [event("task.failed", -8, task)]).map((i) => [i.state, i.ended])).toEqual([["ready", undefined]]);
  });

  test("replies after the end make no work and no ending", () => {
    const task = entry("5", { state: "completed" });
    expect(read([], [event("message.posted", -1, task)])).toEqual([]);
  });

  test("the same task from two requests is listed once, as ended", () => {
    const items = read([claimed(), entry("132", { state: "completed", result: "F-1" })]);
    expect(items.map((i) => [i.id, i.state])).toEqual([["#132", "done"]]);
  });

  test("a claim by the operator names no agent", () => {
    const item = one(entry("8", { state: "claimed", claim: { actor: OPERATOR, until: at(30) } }));
    expect([item.state, item.holder]).toEqual(["claimed", null]);
  });

  test("a board clock ahead of the browser's does not move the end of a lease", () => {
    const item = workFromBoard({ tasks: [claimed(40)], events: [] }, NOW, 30 * MIN)[0];
    expect(item.leaseEndsAt).toBe(NOW + 10 * MIN);
  });

  const junk = gen.oneOf([
    gen.constant(null),
    gen.int({ min: -5, max: 5 }),
    gen.string({ maxLength: 8 }),
    gen.constantFrom("1", "2", "claimed", "ready", "waiting", "blocked", "completed", "failed", "\uD800", "2026-12-24T11:00:00Z", OPERATOR, who("a")),
  ]);
  const labels = gen.record({ hunt: junk, program: junk, kind: junk, "claimed-by": junk, "claimed-at": junk, "ended-by": junk, progress: junk });
  const claimGen = gen.option(gen.record({ actor: junk, until: junk }));
  const task = gen.record({ state: junk, needs: gen.oneOf([junk, gen.array(junk, { maxLength: 3 })]), claim: claimGen, result: junk });
  const message = gen.record({ id: junk, channel: junk, text: junk, labels: gen.oneOf([junk, labels]), task: gen.oneOf([junk, task]) });
  const rowGen = gen.oneOf([junk, gen.record({ message: gen.oneOf([junk, message]) })]);
  const eventGen = gen.oneOf([junk, gen.record({ type: gen.constantFrom("task.failed", "task.expired", "task.blocked", "x"), createdAt: junk, actor: junk, payload: junk, message: gen.oneOf([junk, message]) })]);

  propTest(
    "whatever the board answers, every item can be shown: unique ids, text fields, no broken characters",
    { maxRuns: 300 },
    property(gen.tuple(gen.array(rowGen, { maxLength: 6 }), gen.array(eventGen, { maxLength: 6 })), ([tasks, events]) => {
      const items = workFromBoard({ tasks, events }, NOW);
      expect(new Set(items.map((i) => i.id)).size).toBe(items.length);
      for (const i of items) {
        const texts = [i.id, i.hunt, i.kind, i.title, i.program, i.focus, i.note, i.holder?.agent ?? "", i.lapsed?.agent ?? "", ...(i.waitsFor ?? [])];
        // Throws on a lone surrogate, which the pages' links could not encode.
        texts.forEach((t) => encodeURIComponent(t));
      }
      expect(() => claimHistory(items, NOW)).not.toThrow();
    }),
  );
});

describe("threadHref", () => {
  test("encodes each part of the address", () => {
    expect(threadHref("hunts/a b?c#d", "1&x=2")).toBe("/board/c/hunts/a%20b%3Fc%23d?thread=1%26x%3D2");
  });

  const part = gen.oneOf([gen.string({ maxLength: 6 }), gen.constantFrom("..", ".", "", "%2e%2e", "\\", "//evil.example", "javascript:", "hunts")]);

  propTest(
    "stays on this origin below /board/c/ and keeps the id as the one query value",
    { maxRuns: 500 },
    property(gen.tuple(gen.array(part, { maxLength: 5 }), gen.string({ maxLength: 6 })), ([parts, id]) => {
      const href = threadHref(parts.join("/"), id);
      if (href === "") return;
      const url = new URL(href, "https://zubug.example/active");
      expect([url.origin, url.pathname.startsWith("/board/c/"), url.hash, [...url.searchParams]]).toEqual(["https://zubug.example", true, "", [["thread", new URLSearchParams({ thread: id }).get("thread")!]]]);
    }),
  );
});

describe("claimHistory with board tasks", () => {
  const spans = (items: WorkItem[], now = NOW) => claimHistory(items, now).map((s) => [s.agent, s.workId, s.start, s.end, s.outcome, s.note]);

  test("a claimed task is a claim still held", () => {
    expect(spans(read([claimed()]))).toEqual([["hunter-1a2b", "#132", NOW - 20 * MIN, null, "open", ""]]);
  });

  test("a claim that runs out between two reads ends when its lease did", () => {
    const later = NOW + 50 * MIN;
    expect(spans(expireWork(read([claimed()]), later), later)).toEqual([["hunter-1a2b", "#132", NOW - 20 * MIN, NOW + 40 * MIN, "lapsed", ""]]);
  });

  test.each([
    ["completed", "done"],
    ["failed", "failed"],
  ])("a %s task is one claim by who ended it", (state, outcome) => {
    const task = entry("5", { state, result: "w", reason: "w" }, { "claimed-at": at(-40), "ended-by": "hunter-1a2b", "ended-at": at(-10) });
    expect(spans(read([task]))).toEqual([["hunter-1a2b", "#5", NOW - 40 * MIN, NOW - 10 * MIN, outcome as "done", "w"]]);
  });

  test("a task canceled while nobody held it was never claimed", () => {
    const task = entry("5", { state: "canceled" }, { "ended-by": "orchestrator-1", "ended-at": at(-10) });
    expect(spans(read([task]))).toEqual([]);
  });

  test("a task canceled while claimed ends that claim", () => {
    const task = entry("5", { state: "canceled", reason: "stop" }, { "claimed-by": "hunter-9f", "claimed-at": at(-40), "ended-at": at(-10) });
    expect(spans(read([task]))).toEqual([["hunter-9f", "#5", NOW - 40 * MIN, NOW - 10 * MIN, "canceled", "stop"]]);
  });

  test("a lease that ran out at an unknown time is not drawn", () => {
    expect(spans(read([entry("7", {}, { "claimed-by": "hunter-1a2b", "claimed-at": at(-60) })]))).toEqual([]);
  });

  test("claims are listed oldest first", () => {
    const ended = entry("5", { state: "completed" }, { "claimed-at": at(-90), "ended-by": "scout-2b8e", "ended-at": at(-60) });
    expect(spans(read([claimed(), ended])).map((s) => s[1])).toEqual(["#5", "#132"]);
  });

  test.each([
    ["claimed", entry("9", { state: "claimed", claim: { actor: who("switch"), until: at(30) } })],
    ["blocked", entry("9", { state: "blocked" }, { "blocked-by": "switch", "claimed-at": at(-20) })],
    ["completed", entry("9", { state: "completed" }, { "ended-by": "switch", "ended-at": at(-10) })],
  ])("the script that moved the work is no agent: its claim of a %s task is not drawn", (_name, task) => {
    const blockedAt = event("task.blocked", -5, task, who("switch"));
    expect(spans(read([task, claimed()], [blockedAt])).map((s) => s[0])).toEqual(["hunter-1a2b"]);
  });
});
