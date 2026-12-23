import { describe, expect, test } from "bun:test";

import { deriveAgents, needsYou } from "@/lib/agent-machine";
import { workFromLanes } from "@/lib/work";

import {
  UNREADABLE,
  buttonFor,
  groupAgents,
  highlight,
  needsYouFirst,
  shortName,
  shownAgents,
  spoken,
  spokenDuration,
  waysIn,
  waysOut,
} from "./chart-model";

const NOW = Date.parse("2026-12-23T12:00:00Z");
const ago = (s: number) => new Date(NOW - s * 1000).toISOString();
const row = (agent: string, state: string, seen = 10, over: Record<string, unknown> = {}) => ({
  agent,
  state,
  last_seen: ago(seen),
  ...over,
});
const lane = (id: string, agent: string, seconds: number, title = "Reproduce the settings form issue") => ({
  lane: id,
  title,
  program: "ferrostack/copperkettle",
  display_state: "claimed",
  available: false,
  claim: { agent, machine: "seedbox-7" },
  expires_in_seconds: seconds,
});
const DAY = 24 * 3600;

describe("shownAgents", () => {
  test("unreadable records without a name become one ghost", () => {
    const agents = shownAgents(deriveAgents([{ _raw: "{" }, { _raw: "[" }, row("a", "idle")], [], NOW));
    expect(agents.map((a) => [a.name, a.state])).toEqual([
      ["a", "idle"],
      [UNREADABLE, "offline"],
    ]);
  });
});

describe("groupAgents", () => {
  const work = workFromLanes([lane("h/poc", "old-holder", 3600)], NOW);
  const agents = deriveAgents(
    [
      row("b-idle", "idle"),
      row("a-idle", "idle"),
      row("gone-hours", "offline", 3 * 3600),
      row("gone-minutes", "offline", 200),
      row("gone-weeks", "offline", 20 * DAY),
      row("old-holder", "offline", 3 * DAY),
    ],
    work,
    NOW,
  );
  const names = (list: { name: string }[]) => list.map((a) => a.name);

  test("offline shows the last day and claim holders, newest first, and counts the rest", () => {
    const { offline } = groupAgents(agents, NOW);
    expect([names(offline.list), offline.older]).toEqual([["gone-minutes", "gone-hours", "old-holder"], 1]);
  });

  test("a selected agent that is long gone still gets a bug", () => {
    const { offline } = groupAgents(agents, NOW, "gone-weeks");
    expect([names(offline.list).includes("gone-weeks"), offline.older]).toEqual([true, 0]);
  });

  test("online cells keep the order by name", () => {
    expect(names(groupAgents(agents, NOW).idle.list)).toEqual(["a-idle", "b-idle"]);
  });
});

describe("highlight", () => {
  const [working] = deriveAgents([row("a", "busy")], workFromLanes([lane("h/poc", "a", 3600)], NOW), NOW);
  const [paused] = deriveAgents([row("b", "paused", 10, { paused_from: "idle" })], [], NOW);

  test("a selected agent marches its next moves and dims the rest", () => {
    const got = highlight({ agent: working }, null);
    expect([[...got.march.keys()].sort(), got.dim]).toEqual([["finish", "lost", "pause-working", "stop-claimed"], true]);
  });

  test("the way back from Paused is walked backwards", () => {
    expect(highlight({ agent: paused }, null).march.get("pause-idle")).toBe(true);
  });

  test("a selected state brightens the trails in and out of it", () => {
    const got = highlight({ state: "idle" }, null);
    expect([...got.bright].sort()).toEqual(["back", "expire", "first", "lost", "pause-idle", "start", "stop"]);
  });

  test("a paused agent can fall silent, but comes back to the state it left", () => {
    const got = highlight({ state: "paused" }, null);
    expect([got.bright.has("lost"), got.bright.has("back")]).toEqual([true, false]);
  });

  test("a bug under the pointer brightens its next moves without dimming anything", () => {
    const got = highlight(null, working);
    expect([got.bright.has("finish"), got.dim, got.march.size]).toEqual([true, false, 0]);
  });
});

describe("buttonFor", () => {
  const derive = (r: Record<string, unknown>) => deriveAgents([r], [], NOW)[0];

  test.each([
    ["a running agent", row("a", "busy"), "paused"],
    ["a paused agent", row("a", "paused", 10, { paused_from: "busy" }), "busy"],
    ["an offline agent", row("a", "offline", 900), null],
    ["an unreadable record", { agent: "a", _raw: "{" }, null],
  ])("%s puts its button in %p", (_name, r, cell) => {
    expect(buttonFor(derive(r))).toBe(cell as never);
  });
});

describe("spoken", () => {
  test("says name, state, work and time left", () => {
    const [agent] = deriveAgents([row("hunter-3f2a", "busy")], workFromLanes([lane("h/poc", "hunter-3f2a", 58 * 60)], NOW), NOW);
    expect(spoken(agent, NOW)).toBe("hunter-3f2a, Working, holds Reproduce the settings form issue, 58 minutes left");
  });

  test("says the last heartbeat where there is no work", () => {
    const [agent] = deriveAgents([row("scout-1", "idle", 21)], [], NOW);
    expect(spoken(agent, NOW)).toBe("scout-1, Idle, last heartbeat 21 seconds ago");
  });

  test("says that a claim holder sends no heartbeat", () => {
    const [agent] = deriveAgents([], workFromLanes([lane("h/poc", "ghost", 600)], NOW), NOW);
    expect(spoken(agent, NOW)).toContain("Working, sends no heartbeat, holds");
  });

  test.each([
    [1_000, "1 second"],
    [59_000, "59 seconds"],
    [61_000, "1 minute"],
    [80 * 60_000, "1 hour 20 minutes"],
    [3 * 24 * 3600_000, "3 days"],
    [-5_000, "0 seconds"],
  ])("%p ms is %p", (ms, words) => {
    expect(spokenDuration(ms)).toBe(words);
  });
});

describe("needsYouFirst", () => {
  test("a lease that ran out on an agent that still runs comes first", () => {
    const work = workFromLanes(
      [
        lane("h/holding", "quiet", 3600, "Map the login flow"),
        { ...lane("h/stuck", "runner", -60, "Record the steps"), display_state: "expired" },
      ],
      NOW,
    );
    const agents = deriveAgents([row("quiet", "offline", 900), row("runner", "busy")], work, NOW);
    expect(needsYouFirst(needsYou(agents, work, NOW)).map((n) => n.kind)).toEqual(["lease-ended", "offline-holding"]);
  });
});

describe("the ways in and out of a state", () => {
  const told = (ways: { state: string | null; who: string }[]) => ways.map((w) => [w.state, w.who]);

  test("Working is reached by claiming, starting again, a resume or a heartbeat", () => {
    expect(told(waysIn("working"))).toEqual([
      ["busy", "agent"],
      ["holding", "agent"],
      ["paused", "you"],
      ["offline", "agent"],
    ]);
  });

  test("you pause from any of the four, and that is one way, not four", () => {
    expect(told(waysIn("paused"))).toEqual([[null, "you"]]);
  });

  test("an online agent can always be paused or go silent", () => {
    expect(told(waysOut("holding"))).toEqual([
      ["working", "agent"],
      ["idle", "clock"],
      ["paused", "you"],
      ["offline", "clock"],
    ]);
  });

  test("Offline is left by a heartbeat alone", () => {
    expect(told(waysOut("offline"))).toEqual([[null, "agent"]]);
  });
});

describe("a name cut to fit beside its bug", () => {
  test("a name that fits stays whole", () => {
    expect(shortName("poc-24c1", 8)).toBe("poc-24c1");
  });

  test("a longer one keeps the end that tells agents apart", () => {
    expect(shortName("environment-70a8", 10)).toBe("envi…-70a8");
  });

  test("with room for little more than the end it still starts with the role", () => {
    expect(shortName("hunter-51df", 6)).toBe("h…51df");
  });
});
