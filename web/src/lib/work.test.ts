import { describe, expect, test } from "bun:test";
import { gen, property } from "@anomaly/tear/pbt";
import { propTest } from "@anomaly/tear/pbt/bun";

import { claimHistory, expireWork, parseWorkId, workFromLanes, type WorkItem } from "./work";

const FETCHED = Date.parse("2026-12-23T12:00:00Z");
const MIN = 60_000;

function row(over: Record<string, unknown> = {}) {
  return { lane: "2026-12-01-wave-01/poc", kind: "poc", title: "Reproduce the form issue", display_state: "open", state: "open", available: true, ...over };
}
const claim = { agent: "hunter-3f2a", machine: "seedbox-1" };
const one = (over: Record<string, unknown>) => workFromLanes([row(over)], FETCHED)[0];

describe("workFromLanes", () => {
  test.each([
    ["open", { display_state: "open" }, "ready", ""],
    ["parked", { display_state: "parked" }, "ready", "parked"],
    ["expired", { display_state: "expired", state: "claimed" }, "ready", "lease ended"],
    ["open but not available", { available: false }, "waiting", ""],
    ["claimed", { display_state: "claimed", available: false, claim, expires_in_seconds: 60 }, "claimed", ""],
    ["working", { display_state: "working", available: false, claim, expires_in_seconds: 60 }, "claimed", ""],
    ["claimed with a lease that is over", { display_state: "claimed", claim, expires_in_seconds: 0 }, "ready", "lease ended"],
    ["blocked but claim-eligible", { display_state: "blocked", available: true }, "blocked", ""],
    ["done", { display_state: "done" }, "done", ""],
    ["cancelled", { display_state: "cancelled" }, "canceled", ""],
    ["failed", { display_state: "failed" }, "failed", ""],
    ["unknown", { display_state: "mystery", available: false }, "other", ""],
  ])("%s", (_name, over, state, reason) => {
    const item = one(over);
    expect({ state: item.state, reason: item.reason }).toEqual({ state: state as WorkItem["state"], reason: reason as WorkItem["reason"] });
  });

  test("a live claim has a holder and a lease counted from the fetch", () => {
    const item = one({ display_state: "claimed", available: false, claim, expires_in_seconds: 90, expiring: true });
    expect([item.holder, item.leaseEndsAt, item.expiring]).toEqual([claim, FETCHED + 90_000, true]);
  });

  test("a claim whose lease is over names no holder", () => {
    const item = one({ display_state: "claimed", claim, expires_in_seconds: -5 });
    expect([item.holder, item.leaseEndsAt]).toEqual([null, null]);
  });

  // The server keeps the last holder on a row whose claim ran out.
  test.each([
    ["an expired row", { display_state: "expired", claim, expires_in_seconds: -6 }, { agent: "hunter-3f2a", at: FETCHED - 6000 }],
    ["a claimed row with no time left", { display_state: "claimed", claim, expires_in_seconds: 0 }, { agent: "hunter-3f2a", at: FETCHED }],
    ["an expired row without a time", { display_state: "expired", claim }, { agent: "hunter-3f2a", at: null }],
    ["an expired row that names nobody", { display_state: "expired", claim: {}, expires_in_seconds: -6 }, null],
    ["a live claim", { display_state: "claimed", available: false, claim, expires_in_seconds: 60 }, null],
    ["finished work", { display_state: "done", claim, expires_in_seconds: -6 }, null],
  ])("who held the claim that ran out: %s", (_name, over, lapsed) => {
    expect(one(over).lapsed).toEqual(lapsed);
  });

  test("split parents are dropped and their parts kept", () => {
    const items = workFromLanes([row({ display_state: "split" }), row({ lane: "2026-12-01-wave-01/poc#1/2" })], FETCHED);
    expect(items.map((i) => [i.hunt, i.kind, i.part])).toEqual([["2026-12-01-wave-01", "poc", "1/2"]]);
  });

  test("rows that name no work are skipped", () => {
    expect(workFromLanes([null, 7, "x", [], {}, { lane: 3 }], FETCHED)).toEqual([]);
    expect(workFromLanes({ lanes: [] }, FETCHED)).toEqual([]);
  });

  test("an id without a slash is all kind", () => {
    expect(parseWorkId("no-slash")).toEqual({ hunt: "", kind: "no-slash", part: "" });
  });

  test("the note falls back from board_note to the handoff", () => {
    expect([one({ board_note: "Rate limited", handoff: "old" }).note, one({ handoff: { note: "Needs scope" } }).note]).toEqual(["Rate limited", "Needs scope"]);
  });

  test("title and priority have safe fallbacks", () => {
    const item = one({ title: 5, priority: "urgent!!" });
    expect([item.title, item.priority]).toEqual(["2026-12-01-wave-01/poc", "normal"]);
  });
});

describe("expireWork", () => {
  const held = workFromLanes([row({ display_state: "claimed", available: false, claim, expires_in_seconds: 60 })], FETCHED);

  test("keeps the same array while every lease holds", () => {
    expect(expireWork(held, FETCHED + 59_000)).toBe(held);
  });

  test("turns an ended lease back into ready work", () => {
    const [item] = expireWork(held, FETCHED + 60_000);
    expect([item.state, item.reason, item.holder]).toEqual(["ready", "lease ended", null]);
    expect(item.lapsed).toEqual({ agent: "hunter-3f2a", at: FETCHED + 60_000 });
  });
});

const NOW = FETCHED;
const LANE = "2026-12-01-wave-01/poc";
let seq = 0;
function event(name: string, minutesAgo: number, agent: string, extra: Record<string, unknown> = {}) {
  const at = NOW - minutesAgo * MIN;
  return {
    seq: ++seq,
    ts: new Date(at).toISOString(),
    event: name,
    data: { lane: LANE, kind: "poc", agent, attempt: 1, ...(name === "lane_claimed" ? { expires_at: new Date(at + 120 * MIN).toISOString() } : { note: "" }), ...extra },
  };
}
function held(agent: string): WorkItem[] {
  return workFromLanes([row({ display_state: "claimed", available: false, claim: { agent, machine: "m" }, expires_in_seconds: 600 })], NOW);
}
const brief = (events: unknown, work: WorkItem[] = []) =>
  claimHistory(events, work, NOW).map((s) => ({
    agent: s.agent,
    start: s.start === null ? null : (NOW - s.start) / MIN,
    end: s.end === null ? null : (NOW - s.end) / MIN,
    outcome: s.outcome,
  }));

describe("claimHistory", () => {
  test("a claim that was finished", () => {
    expect(brief([event("lane_claimed", 50, "a"), event("lane_done", 20, "a")])).toEqual([{ agent: "a", start: 50, end: 20, outcome: "done" }]);
  });

  test("a claim that ended blocked keeps the note", () => {
    const spans = claimHistory([event("lane_claimed", 50, "a"), event("lane_blocked", 20, "a", { note: "Needs scope" })], [], NOW);
    expect([spans[0].outcome, spans[0].note, spans[0].hunt]).toEqual(["blocked", "Needs scope", "2026-12-01-wave-01"]);
  });

  test("a claim the work list says is still held stays open", () => {
    expect(brief([event("lane_claimed", 50, "a")], held("a"))).toEqual([{ agent: "a", start: 50, end: null, outcome: "open" }]);
  });

  test("claimed again by another agent: the first ends at the second claim", () => {
    expect(brief([event("lane_claimed", 50, "a"), event("lane_claimed", 30, "b")], held("b"))).toEqual([
      { agent: "a", start: 50, end: 30, outcome: "unknown" },
      { agent: "b", start: 30, end: null, outcome: "open" },
    ]);
  });

  test("a claim with no result ends at its expiry", () => {
    expect(brief([event("lane_claimed", 500, "a")])).toEqual([{ agent: "a", start: 500, end: 380, outcome: "unknown" }]);
  });

  test("a claim released early, unexpired and no longer held, ends now at the latest", () => {
    expect(brief([event("lane_claimed", 10, "a")])).toEqual([{ agent: "a", start: 10, end: 0, outcome: "unknown" }]);
  });

  test("a result without a claim in the data has no start", () => {
    expect(brief([event("lane_done", 20, "a")])).toEqual([{ agent: "a", start: null, end: 20, outcome: "done" }]);
  });

  test("a renewal of the same claim is one span", () => {
    expect(brief([event("lane_claimed", 100, "a"), event("lane_claimed", 40, "a")], held("a"))).toEqual([{ agent: "a", start: 100, end: null, outcome: "open" }]);
  });

  test("a new attempt by the same agent is a new span", () => {
    const spans = brief([event("lane_claimed", 100, "a"), event("lane_claimed", 40, "a", { attempt: 2 })], held("a"));
    expect(spans.map((s) => s.outcome)).toEqual(["unknown", "open"]);
  });

  test("held work with no loaded claim event is an open span without a start", () => {
    expect(brief([], held("a"))).toEqual([{ agent: "a", start: null, end: null, outcome: "open" }]);
  });

  const lapsed = (agent: string, secondsLeft?: number): WorkItem[] =>
    workFromLanes([row({ display_state: "expired", claim: { agent }, expires_in_seconds: secondsLeft })], NOW);

  // Renewals are not logged, so the row knows the end better than the claim event.
  test("a claim that ran out ends when the row says", () => {
    expect(brief([event("lane_claimed", 500, "a")], lapsed("a", -10 * 60))).toEqual([{ agent: "a", start: 500, end: 10, outcome: "lapsed" }]);
  });

  test("only the last claim of the work ran out", () => {
    const events = [event("lane_claimed", 500, "a"), event("lane_done", 450, "a"), event("lane_claimed", 300, "a")];
    expect(brief(events, lapsed("a", -60)).map((s) => s.outcome)).toEqual(["done", "lapsed"]);
  });

  test("another agent's open claim is not the one that ran out", () => {
    expect(brief([event("lane_claimed", 50, "b")], lapsed("a", -60)).map((s) => [s.agent, s.outcome])).toEqual([
      ["b", "unknown"],
      ["a", "lapsed"],
    ]);
  });

  test("a claim older than the loaded events ran out: a span without a start", () => {
    expect(brief([], lapsed("a", -10 * 60))).toEqual([{ agent: "a", start: null, end: 10, outcome: "lapsed" }]);
  });

  test("an earlier holder's later-overtaken claim is not listed twice", () => {
    const events = [event("lane_claimed", 90, "a"), event("lane_claimed", 30, "b")];
    expect(brief(events, lapsed("a", -60 * 60)).map((s) => s.agent)).toEqual(["a", "b"]);
  });

  test("a lapse without a time ends as before, but says lapsed", () => {
    expect(brief([event("lane_claimed", 500, "a")], lapsed("a"))).toEqual([{ agent: "a", start: 500, end: 380, outcome: "lapsed" }]);
  });

  test("junk is ignored", () => {
    expect(claimHistory([null, 3, {}, { event: "lane_claimed" }, { event: "lane_done", ts: "soon", data: { lane: LANE } }, { event: "gate_check", ts: new Date(NOW).toISOString(), data: {} }], [], NOW)).toEqual([]);
    expect(claimHistory("events", [], NOW)).toEqual([]);
  });

  const story = [
    event("lane_claimed", 500, "a"),
    event("lane_done", 450, "a"),
    event("lane_claimed", 400, "b"),
    event("lane_claimed", 300, "c"),
    event("lane_blocked", 250, "c"),
    event("lane_done", 200, "d"),
  ];
  propTest(
    "the order the events arrive in does not matter",
    property(gen.array(gen.int({ min: 0, max: 1000 }), { minLength: story.length, maxLength: story.length }), (keys) => {
      const shuffled = story.map((e, i) => [keys[i], e] as const).sort((a, b) => a[0] - b[0]).map(([, e]) => e);
      expect(claimHistory(shuffled, [], NOW), "same-spans-in-any-order").toEqual(claimHistory(story, [], NOW));
    }),
  );
});
