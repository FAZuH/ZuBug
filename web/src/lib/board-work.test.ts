import { describe, expect, test } from "bun:test";
import { gen, property } from "@anomaly/tear/pbt";
import { propTest } from "@anomaly/tear/pbt/bun";

import { claimHistory, expireWork, joinWork, threadHref, workFromBoard, workFromLanes, type WorkItem } from "./work";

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
      expect(() => claimHistory([], items, NOW)).not.toThrow();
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
  const spans = (items: WorkItem[], now = NOW) => claimHistory([], items, now).map((s) => [s.agent, s.workId, s.start, s.end, s.outcome, s.note]);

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

  test("claims of lanes and of the board stand side by side", () => {
    const events = [{ seq: 1, ts: at(-30), event: "lane_done", data: { lane: "h/poc", agent: "a" } }];
    expect(claimHistory(events, read([claimed()]), NOW).map((s) => s.workId)).toEqual(["h/poc", "#132"]);
  });
});

describe("joinWork: lanes that scripts/lanes-to-board.py moved", () => {
  const HUNT = "2026-12-24-example";
  const LANE = HUNT + "/poc";
  const MOVED = "made-up title\n\nMoved from lane " + LANE + ".";
  const lane = (over: Task = {}) => ({ lane: LANE, kind: "poc", display_state: "blocked", state: "blocked", available: false, ...over });
  /** The task as the script posts and then blocks it: never claimed. */
  const moved = (task: Task = {}, labels: Record<string, string> = {}, text = MOVED) =>
    entry("9", { state: "blocked", by: who("switch"), blocked: { reason: "need an account" }, ...task }, { kind: "poc", key: LANE, "blocked-by": "hunter-9f", ...labels }, text);
  /** A task somebody else made: the script keeps it for the lane if it has the lane's key. */
  const made = (key: string) => entry("9", { state: "blocked" }, { kind: "poc", key });
  const ids = (rows: unknown[], tasks: unknown[], events: unknown[] = []) => joinWork(workFromLanes(rows, NOW), read(tasks, events)).map((w) => w.id);

  test("a blocked lane is left out, the task alone says what the work is", () => {
    expect(ids([lane()], [moved()])).toEqual(["#9"]);
  });

  test.each(["completed", "failed", "canceled"])("stays out after its task is %s", (state) => {
    expect(ids([lane()], [moved({ state })])).toEqual(["#9"]);
  });

  test("stays out when only the event of an ending on the board's page names the task", () => {
    const task = moved({ state: "canceled" });
    expect(ids([lane()], [], [event("task.canceled", -5, task, OPERATOR)])).toEqual(["#9"]);
  });

  test("is found by its task after the lane's focus changed", () => {
    expect(ids([lane({ focus: "api" })], [moved()])).toEqual(["#9"]);
  });

  test.each([
    ["no focus", {}, LANE],
    ["a focus", { focus: "auth" }, LANE + "/focus=auth"],
  ])("is left out for a task that was there before with its key: %s", (_name, over, key) => {
    expect(ids([lane(over)], [made(key)])).toEqual(["#9"]);
  });

  test.each([
    ["nobody moved anything", [lane()], []],
    ["an agent quotes the line", [lane()], [entry("9", {}, { kind: "poc" }, MOVED)]],
    ["the line is part of a longer one", [lane()], [moved({}, { key: "" }, "Was it Moved from lane " + LANE + ". Or not?")]],
    ["the line names another lane than the labels", [lane()], [moved({}, { kind: "scout", key: "" })]],
    ["the labels name another lane than the line", [lane({ lane: HUNT + "/scout", kind: "scout" })], [moved({}, { kind: "scout", key: "" })]],
    ["the key is for another focus", [lane({ focus: "auth" })], [made(LANE + "/focus=api")]],
    ["the key is for one finding", [lane()], [made(LANE + "/finding=made-up")]],
    ["the key is for one part of the work", [lane({ lane: LANE + "#1/2" })], [made(LANE)]],
  ])("a lane stays when %s", (_name, rows, tasks) => {
    expect(ids(rows, tasks)).toContain((rows[0] as { lane: string }).lane);
  });

  test.each([
    ["open", { display_state: "open", state: "open", available: true }],
    ["done", { display_state: "done", state: "done" }],
    ["failed", { display_state: "failed", state: "failed" }],
    ["claimed", { display_state: "claimed", state: "claimed", claim: { agent: "hunter-9f" }, expires_in_seconds: 60 }],
    ["blocked with a claim that still runs", { claim: { agent: "hunter-9f" }, expires_in_seconds: 60 }],
    ["blocked with a claim whose end is not known", { claim: { agent: "hunter-9f" } }],
  ])("a lane that is %s is never left out", (_name, over) => {
    expect(ids([lane(over)], [moved()])).toEqual([LANE, "#9"]);
  });

  const events = [
    { seq: 1, ts: at(-50), event: "lane_claimed", data: { lane: LANE, agent: "hunter-9f" } },
    { seq: 2, ts: at(-40), event: "lane_blocked", data: { lane: LANE, agent: "hunter-9f", note: "need an account" } },
  ];
  const history = (task: ReturnType<typeof entry>) => {
    const work = joinWork(workFromLanes([lane()], NOW), read([task], [event("task.blocked", -5, task, who("switch"))]));
    return claimHistory(events, work, NOW).map((s) => [s.workId, s.agent, s.outcome, s.end]);
  };

  test.each([
    ["the script's task", moved()],
    ["a task that was there before", made(LANE)],
  ])("is blocked once in the claim timeline, as its own events say: %s", (_name, task) => {
    const named = { ...task, message: { ...task.message, labels: { ...task.message.labels, "blocked-by": "hunter-9f" } } };
    expect(history(named)).toEqual([[LANE, "hunter-9f", "blocked", NOW - 40 * MIN]]);
  });

  test("keeps the claim of somebody who took the task on the board and got stuck", () => {
    expect(history(moved({}, { "claimed-at": at(-20), "blocked-by": "hunter-1a2b" }))).toEqual([
      [LANE, "hunter-9f", "blocked", NOW - 40 * MIN],
      ["#9", "hunter-1a2b", "blocked", NOW - 5 * MIN],
    ]);
  });

  // As `/api/lanes` answers for a lane the script closed: no claim, and its release note.
  const closed = (note: string, over: Task = {}) => lane({ display_state: "done", state: "done", board_note: note, handoff: null, ...over });
  const NOTE = "moved to board task #9";

  test("a lane the script closed is left out without its task, loaded or not", () => {
    expect(ids([closed(NOTE)], [])).toEqual([]);
  });

  test("a closed lane that was cancelled afterwards is left out too", () => {
    expect(ids([closed(NOTE, { display_state: "cancelled", state: "cancelled" })], [])).toEqual([]);
  });

  test.each([
    ["done by an agent", closed("Mapped the flow")],
    ["done with more than the script's note", closed(NOTE + ", and tested")],
    ["done with a note that only mentions a move", closed("was " + NOTE)],
    ["done with a note that names no task", closed("moved to board task #")],
    ["open with those words handed on", lane({ display_state: "open", state: "open", handoff: { note: NOTE } })],
    ["blocked with those words and no task", lane({ board_note: NOTE })],
    ["failed with those words", closed(NOTE, { display_state: "failed", state: "failed" })],
    ["claimed with those words", closed(NOTE, { display_state: "claimed", state: "claimed", claim: { agent: "switch" }, expires_in_seconds: 60 })],
  ])("a lane stays when it is %s", (_name, row) => {
    expect(ids([row], [])).toEqual([LANE]);
  });

  const claim = (seq: number, min: number, agent: string, name = LANE) => ({ seq, ts: at(min), event: "lane_claimed", data: { lane: name, agent, expires_at: at(min + 7 * 24 * 60) } });
  const done = (seq: number, min: number, agent: string, note: string, name = LANE) => ({ seq, ts: at(min), event: "lane_done", data: { lane: name, agent, note } });
  const spans = (log: unknown[], rows: unknown[] = [closed(NOTE)]) =>
    claimHistory(log, joinWork(workFromLanes(rows, NOW), []), NOW).map((s) => [s.agent, s.outcome, s.start, s.end]);

  test("the script's claim is not drawn, and ends the claim an agent handed on before it", () => {
    expect(spans([claim(1, -90, "hunter-9f"), claim(2, -10, "switch"), done(3, -9, "switch", NOTE)])).toEqual([["hunter-9f", "unknown", NOW - 90 * MIN, NOW - 10 * MIN]]);
  });

  test.each([
    ["its claim is older than the loaded events", [done(3, -9, "switch", NOTE)]],
    ["its ending is not loaded yet", [claim(2, -10, "switch")]],
  ])("nothing of the script's is drawn when %s", (_name, log) => {
    expect(spans(log)).toEqual([]);
  });

  test("a lane the script still holds is drawn as held: it is only half moved", () => {
    const held = closed("", { display_state: "claimed", state: "claimed", claim: { agent: "switch" }, expires_in_seconds: 60 });
    expect(spans([claim(2, -10, "switch")], [held])).toEqual([["switch", "open", NOW - 10 * MIN, null]]);
  });

  const action = gen.record({ done: gen.bool(), agent: gen.constantFrom("switch", "hunter-9f", "scout-2b8e"), lane: gen.constantFrom(LANE, HUNT + "/scout"), min: gen.int({ min: -300, max: 0 }) });

  propTest(
    "draws no finished claim of the script, and every ending of an agent, whatever was logged",
    { maxRuns: 500 },
    property(gen.array(action, { maxLength: 8 }), (actions) => {
      const log = actions.map((a, i) => (a.done ? done(i, a.min, a.agent, "made-up", a.lane) : claim(i, a.min, a.agent, a.lane)));
      const drawn = claimHistory(log, [], NOW);
      expect(drawn.filter((s) => s.agent === "switch")).toEqual([]);
      expect(drawn.filter((s) => s.outcome === "done").length).toBe(actions.filter((a) => a.done && a.agent !== "switch").length);
    }),
  );

  const kind = gen.constantFrom("poc", "scout", "poc-video");
  const focus = gen.constantFrom("", "api");
  const laneGen = gen.record({ kind, focus, part: gen.constantFrom("", "#1/2"), state: gen.constantFrom("blocked", "open", "claimed", "done"), held: gen.bool(), note: gen.constantFrom("", NOTE, "mapped") });
  const taskGen = gen.record({
    kind,
    by: gen.constantFrom("switch", "hunter-1a2b"),
    named: gen.array(kind, { maxLength: 3 }),
    key: gen.option(gen.tuple(kind, focus)),
    state: gen.constantFrom("ready", "blocked", "completed"),
  });

  propTest(
    "leaves out only blocked or closed lanes without a running claim, and no more blocked ones than there are tasks",
    { maxRuns: 500 },
    property(gen.tuple(gen.array(laneGen, { maxLength: 6 }), gen.array(taskGen, { maxLength: 3 })), ([lanes, tasks]) => {
      const rows = lanes.map((l) => ({ lane: `${HUNT}/${l.kind}${l.part}`, focus: l.focus, display_state: l.state, board_note: l.note, ...(l.held ? { claim: { agent: "hunter-9f" }, expires_in_seconds: 60 } : {}) }));
      // One lane for each id, as zb keeps them.
      const items = workFromLanes([...new Map(rows.map((r) => [r.lane, r])).values()], NOW);
      const board = read(
        tasks.map((t, i) =>
          entry(
            String(i + 1),
            { state: t.state, by: who(t.by) },
            { kind: t.kind, ...(t.key ? { key: `${HUNT}/${t.key[0]}${t.key[1] && "/focus=" + t.key[1]}` } : {}) },
            t.named.map((k) => `Moved from lane ${HUNT}/${k}.`).join("\n"),
          ),
        ),
      );
      const kept = new Set(joinWork(items, board).map((w) => w.id));
      const left = items.filter((w) => !kept.has(w.id));
      expect(left.filter((w) => w.claimRuns || !(w.state === "blocked" || (w.state === "done" && w.note === NOTE)))).toEqual([]);
      expect(left.filter((w) => w.state === "blocked").length).toBeLessThanOrEqual(board.length);
      expect(items.filter((w) => w.state === "done" && !w.claimRuns && w.note === NOTE && kept.has(w.id))).toEqual([]);
      expect(board.every((w) => kept.has(w.id))).toBe(true);
    }),
  );
});
