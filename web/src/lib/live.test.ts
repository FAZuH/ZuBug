import { describe, expect, test } from "bun:test";

import { LiveStore } from "./live";
import { fakeHost, flush } from "./test-host";

/** A store over an in-memory server a test can change and break. */
function setup(state = "busy") {
  const clock = fakeHost();
  const server = {
    agents: [{ agent: "a", state }] as Record<string, unknown>[],
    lanes: [] as Record<string, unknown>[],
    fail: { agents: "", lanes: "" },
    calls: { agents: 0, lanes: 0 },
  };
  const answer = async (kind: "agents" | "lanes") => {
    server.calls[kind]++;
    if (server.fail[kind]) throw new Error(server.fail[kind]);
    return { [kind]: structuredClone(server[kind]) };
  };
  const store = new LiveStore({ ...clock.host, fetchAgents: () => answer("agents"), fetchWork: () => answer("lanes") });
  const snap = () => store.getSnapshot();
  const listen = async () => {
    const stop = store.subscribe(() => {});
    await flush();
    return stop;
  };
  const poll = async () => {
    await store.refresh();
    await flush();
  };
  const moves = () => snap().moves.map((m) => [m.from, m.to]);
  return { clock, server, store, snap, listen, poll, moves };
}

const held = (seconds = 3600) => [{ lane: "h/poc", display_state: "claimed", available: false, claim: { agent: "a", machine: "m" }, expires_in_seconds: seconds }];

describe("fetching", () => {
  test("one failing side keeps the other", async () => {
    const t = setup();
    t.server.fail.lanes = "upstream unavailable";
    await t.listen();
    expect([t.snap().agents?.length, t.snap().work, t.snap().workError, t.snap().agentsError]).toEqual([1, null, "upstream unavailable", ""]);
  });

  test("a failure keeps the last data and the next success clears it", async () => {
    const t = setup();
    await t.listen();
    t.server.fail.agents = "database error";
    await t.poll();
    expect([t.snap().agents?.length, t.snap().agentsError]).toEqual([1, "database error"]);
    t.server.fail.agents = "";
    await t.poll();
    expect(t.snap().agentsError).toBe("");
  });

  test("a body without the list is a failure, not an empty page", async () => {
    const clock = fakeHost();
    const store = new LiveStore({ ...clock.host, fetchAgents: async () => ({ error: "nope" }), fetchWork: async () => ({ lanes: [] }) });
    store.subscribe(() => {});
    await flush();
    expect([store.getSnapshot().agents, store.getSnapshot().agentsError]).toEqual([null, "unexpected response: no agents list"]);
  });

  test("never two requests for the same thing in flight", async () => {
    const clock = fakeHost();
    let calls = 0;
    const releases: (() => void)[] = [];
    const slow = () => {
      calls++;
      return new Promise((resolve) => releases.push(() => resolve({ agents: [] })));
    };
    const store = new LiveStore({ ...clock.host, fetchAgents: slow, fetchWork: async () => ({ lanes: [] }) });
    store.subscribe(() => {});
    store.fast();
    await clock.advance(120_000);
    void store.refresh();
    void store.refresh();
    expect(calls).toBe(1);
    releases[0]();
    await flush();
    // The two refreshes wanted newer data: one follow-up, not two.
    expect(calls).toBe(2);
  });

  test("slow pace: agents every 30s, work every 60s", async () => {
    const t = setup();
    await t.listen();
    await t.clock.advance(60_000);
    expect(t.server.calls).toEqual({ agents: 3, lanes: 2 });
  });

  test("fast pace: agents every 5s, work every 10s, until released", async () => {
    const t = setup();
    await t.listen();
    const release = t.store.fast();
    await t.clock.advance(20_000);
    expect(t.server.calls).toEqual({ agents: 5, lanes: 3 });
    release();
    await t.clock.advance(20_000);
    expect(t.server.calls).toEqual({ agents: 5, lanes: 3 });
  });

  test("nothing is asked while hidden, and at once when shown", async () => {
    const t = setup();
    await t.listen();
    await t.clock.show(false);
    await t.clock.advance(300_000);
    await t.store.refresh();
    expect(t.server.calls).toEqual({ agents: 1, lanes: 1 });
    await t.clock.show(true);
    expect(t.server.calls).toEqual({ agents: 2, lanes: 2 });
  });

  test("stops when nobody listens and starts again for the next one", async () => {
    const t = setup();
    const first = await t.listen();
    const second = await t.listen();
    first();
    await t.clock.advance(30_000);
    expect(t.server.calls.agents).toBe(2);
    second();
    await t.clock.advance(300_000);
    expect([t.server.calls.agents, t.clock.timers()]).toEqual([2, 0]);
    await t.listen();
    expect(t.server.calls.agents).toBe(3);
  });
});

describe("moves", () => {
  test("none on the first load, though the work arrives after the agents", async () => {
    const t = setup();
    t.server.lanes = held();
    await t.listen();
    expect([t.snap().agents?.[0].state, t.snap().moves]).toEqual(["working", []]);
  });

  test("none for what changed while nobody listened", async () => {
    const t = setup("idle");
    const stop = await t.listen();
    stop();
    t.server.agents = [{ agent: "a", state: "busy" }];
    await t.listen();
    expect([t.snap().agents?.[0].state, t.moves()]).toEqual(["busy", []]);
  });

  test("a real change gives exactly one move", async () => {
    const t = setup();
    await t.listen();
    t.server.lanes = held();
    await t.poll();
    await t.poll();
    expect(t.moves()).toEqual([["busy", "working"]]);
  });

  test("none when the work request fails, even after the lease would have ended", async () => {
    const t = setup("idle");
    t.server.lanes = held(20);
    await t.listen();
    t.server.fail.lanes = "upstream unavailable";
    await t.poll();
    await t.clock.advance(60_000);
    expect(t.moves()).toEqual([]);
  });

  test("none when the work request comes back with other claims", async () => {
    const t = setup();
    t.server.fail.lanes = "upstream unavailable";
    await t.listen();
    t.server.fail.lanes = "";
    t.server.lanes = held();
    await t.poll();
    expect([t.snap().agents?.[0].state, t.moves()]).toEqual(["working", []]);
  });

  test("a change of presence still moves while the work is failing", async () => {
    const t = setup();
    t.server.lanes = held();
    await t.listen();
    t.server.fail.lanes = "upstream unavailable";
    await t.poll();
    t.server.agents = [{ agent: "a", state: "idle" }];
    await t.poll();
    expect(t.moves()).toEqual([["working", "holding"]]);
  });

  test("a lease that ends between polls moves the agent", async () => {
    const t = setup("idle");
    t.server.lanes = held(10);
    await t.listen();
    await t.clock.advance(10_000);
    expect([t.moves(), t.snap().work?.[0].state, t.server.calls.lanes]).toEqual([[["holding", "idle"]], "ready", 1]);
  });

  test("ids rise and only the last 50 are kept", async () => {
    const t = setup("idle");
    await t.listen();
    for (let i = 0; i < 55; i++) {
      t.server.agents = [{ agent: "a", state: i % 2 ? "idle" : "busy" }];
      await t.poll();
    }
    expect([t.snap().moves.length, t.snap().moves[0].id, t.snap().moves[49].id]).toEqual([50, 6, 55]);
  });
});

describe("applyPresence", () => {
  test("shows the command's effect until the server row changes", async () => {
    const t = setup();
    await t.listen();
    t.store.applyPresence("a", { agent: "a", state: "paused", paused_from: "busy" });
    expect([t.snap().agents?.[0].state, t.moves()]).toEqual(["paused", [["busy", "paused"]]]);
    await t.poll();
    expect(t.snap().agents?.[0].state).toBe("paused");
    t.server.agents = [{ agent: "a", state: "idle" }];
    await t.poll();
    expect(t.snap().agents?.[0].state).toBe("idle");
  });

  test("ignores an agent the server never listed", async () => {
    const t = setup();
    await t.listen();
    const before = t.snap();
    t.store.applyPresence("ghost", { state: "paused" });
    expect(t.snap()).toBe(before);
  });
});
