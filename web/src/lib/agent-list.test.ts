import { describe, expect, test } from "bun:test";

import { facetValues, narrow, queryOf, sortAgents, statusCounts } from "./agent-list";
import type { LiveAgent } from "./agent-machine";

const NOW = 1_000_000_000_000;
const HOUR = 3_600_000;

function agent(name: string, over: Partial<LiveAgent> = {}): LiveAgent {
  return {
    name,
    state: "idle",
    machine: "box-1",
    session: "",
    project: "demo",
    firstSeen: NOW - 48 * HOUR,
    lastSeen: NOW,
    work: [],
    stopped: false,
    resumeTo: null,
    reports: true,
    broken: false,
    ...over,
  };
}

const lease = (title: string, endsIn: number) =>
  ({ title, program: "acme/shop", leaseEndsAt: NOW + endsIn }) as LiveAgent["work"][number];

const names = (list: LiveAgent[]) => list.map((a) => a.name);

describe("queryOf", () => {
  test("an empty query shows everything by status", () => {
    expect(queryOf("")).toEqual({ q: "", status: "all", machines: [], projects: [], seen: "any", sort: "status" });
  });

  test("unknown values fall back, so a bad link never empties the list", () => {
    const query = queryOf("?status=gone&seen=toString&sort=constructor");
    expect([query.status, query.seen, query.sort]).toEqual(["all", "any", "status"]);
  });

  test("sort names of the old table still work", () => {
    expect(queryOf("?sort=last_seen&dir=desc").sort).toBe("seen");
    expect(queryOf("?sort=state").sort).toBe("status");
  });
});

describe("narrow", () => {
  const agents = [
    agent("hunter-1", { work: [lease("Check the invite flow", HOUR)] }),
    agent("scout-2", { machine: "box-2", project: "other" }),
    agent("poc-3", { lastSeen: NOW - 2 * HOUR }),
    agent("ghost", { lastSeen: null }),
  ];

  test("search reaches the title and program of held work", () => {
    expect(names(narrow(agents, queryOf("?q=INVITE"), NOW))).toEqual(["hunter-1"]);
    expect(names(narrow(agents, queryOf("?q=acme/shop"), NOW))).toEqual(["hunter-1"]);
  });

  test("facets combine", () => {
    expect(names(narrow(agents, queryOf("?machine=box-2&project=other"), NOW))).toEqual(["scout-2"]);
    expect(names(narrow(agents, queryOf("?machine=box-2&project=demo"), NOW))).toEqual([]);
  });

  test("a seen window drops the silent and the never seen", () => {
    expect(names(narrow(agents, queryOf("?seen=1h"), NOW))).toEqual(["hunter-1", "scout-2"]);
  });
});

test("counts: online is everyone but the offline", () => {
  const counts = statusCounts([agent("a"), agent("b", { state: "offline" }), agent("c", { state: "working" })]);
  expect([counts.all, counts.online, counts.idle, counts.working, counts.offline, counts.paused]).toEqual([3, 2, 1, 1, 1, 0]);
});

describe("sortAgents", () => {
  const agents = [
    agent("d", { state: "offline", lastSeen: NOW - HOUR }),
    agent("c", { state: "working", work: [lease("late", 2 * HOUR)] }),
    agent("b", { state: "working", work: [lease("soon", HOUR)] }),
    agent("a", { lastSeen: null }),
  ];

  test("by status, then name", () => {
    expect(names(sortAgents(agents, "status"))).toEqual(["b", "c", "a", "d"]);
  });

  test("by last seen, never seen last", () => {
    expect(names(sortAgents(agents, "seen"))).toEqual(["b", "c", "d", "a"]);
  });

  test("by lease, those without one after, by name", () => {
    expect(names(sortAgents(agents, "lease"))).toEqual(["b", "c", "a", "d"]);
  });
});

test("facets offer what agents have and what the link chose, without blanks", () => {
  expect(facetValues([agent("a"), agent("b", { machine: "" })], "machine", ["box-9"])).toEqual(["box-1", "box-9"]);
});
