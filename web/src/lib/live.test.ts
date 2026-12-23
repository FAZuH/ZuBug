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
    /** true: answers of this kind wait until `release`. */
    hold: { agents: false, lanes: false },
  };
  const waiting = { agents: [] as (() => void)[], lanes: [] as (() => void)[] };
  const release = async (kind: "agents" | "lanes") => {
    server.hold[kind] = false;
    for (const send of waiting[kind].splice(0)) send();
    await flush();
  };
  // Like a server: the answer shows the world as it was when asked.
  const answer = async (kind: "agents" | "lanes") => {
    server.calls[kind]++;
    const body = { [kind]: structuredClone(server[kind]) };
    const failure = server.fail[kind];
    if (server.hold[kind]) await new Promise<void>((send) => waiting[kind].push(send));
    if (failure) throw new Error(failure);
    return body;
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
  // The page polls agents every 5 s and work every 10 s; these ask one side only.
  const agentsAlone = async (change: () => void) => {
    const stop = store.fast();
    change();
    await clock.advance(5_000);
    return stop;
  };
  const workAlone = async (change: () => void) => {
    // An early extra agents request at 7 s puts its next ones off the work's beat.
    await clock.advance(7_000);
    store.fast()();
    await flush();
    await clock.advance(52_500);
    change();
    await clock.advance(500);
  };
  return { clock, server, store, snap, listen, poll, moves, release, agentsAlone, workAlone };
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

// Agents and work are asked at different times. A change seen on one side is
// shown together with the other side's answer, so no state is invented.
describe("one true picture", () => {
  const finishAndStop = (t: ReturnType<typeof setup>) => () => {
    t.server.agents = [{ agent: "a", state: "idle" }];
    t.server.lanes = [];
  };
  const startAndClaim = (t: ReturnType<typeof setup>) => () => {
    t.server.agents = [{ agent: "a", state: "busy" }];
    t.server.lanes = held();
  };

  test.each(["agentsAlone", "workAlone"] as const)("finish and stop at once is one move (%s sees it first)", async (first) => {
    const t = setup("busy");
    t.server.lanes = held();
    await t.listen();
    await t[first](finishAndStop(t));
    await t.clock.advance(60_000);
    expect(t.moves()).toEqual([["working", "idle"]]);
  });

  test.each(["agentsAlone", "workAlone"] as const)("start and claim at once is one move (%s sees it first)", async (first) => {
    const t = setup("idle");
    await t.listen();
    await t[first](startAndClaim(t));
    await t.clock.advance(60_000);
    expect(t.moves()).toEqual([["idle", "working"]]);
  });

  test("only stops and still holds: working to holding", async () => {
    const t = setup("busy");
    t.server.lanes = held();
    await t.listen();
    await t.agentsAlone(() => (t.server.agents = [{ agent: "a", state: "idle" }]));
    expect(t.moves()).toEqual([["working", "holding"]]);
  });

  test("only finishes: working to busy", async () => {
    const t = setup("busy");
    t.server.lanes = held();
    await t.listen();
    await t.workAlone(() => (t.server.lanes = []));
    expect(t.moves()).toEqual([["working", "busy"]]);
  });

  test("a change asks the other side once, at once", async () => {
    const t = setup("idle");
    await t.listen();
    await t.agentsAlone(startAndClaim(t));
    expect(t.server.calls).toEqual({ agents: 2, lanes: 2 });
  });

  test("the other side fails: the move is made and the error is set", async () => {
    const t = setup("busy");
    t.server.lanes = held();
    await t.listen();
    await t.agentsAlone(() => {
      t.server.agents = [{ agent: "a", state: "idle" }];
      t.server.fail.lanes = "upstream unavailable";
    });
    expect([t.moves(), t.snap().workError]).toEqual([[["working", "holding"]], "upstream unavailable"]);
  });

  test("the other side never answers: the move comes with the next answer of the first", async () => {
    const t = setup("busy");
    t.server.lanes = held();
    await t.listen();
    await t.agentsAlone(() => {
      t.server.agents = [{ agent: "a", state: "idle" }];
      t.server.hold.lanes = true;
    });
    expect(t.moves(), "held back while the work is on its way").toEqual([]);
    await t.clock.advance(5_000);
    expect(t.moves(), "shown with the next agents answer").toEqual([["working", "holding"]]);
  });

  test("a change on both sides during refresh resolves it with one move", async () => {
    const t = setup("busy");
    t.server.lanes = held();
    await t.listen();
    finishAndStop(t)();
    await t.store.refresh();
    expect(t.moves()).toEqual([["working", "idle"]]);
  });

  test("refresh resolves only when the newer data is shown", async () => {
    const t = setup("idle");
    await t.listen();
    t.server.hold.lanes = true;
    await t.clock.advance(60_000);
    await t.clock.advance(1_000);
    startAndClaim(t)();
    t.server.hold.lanes = false;
    let shown: string | undefined;
    void t.store.refresh().then(() => (shown = t.snap().agents?.[0].state));
    await flush();
    expect(shown, "the work request from before the refresh is still out").toBeUndefined();
    await t.release("lanes");
    expect([shown, t.moves()]).toEqual(["working", [["idle", "working"]]]);
  });

  test("refresh also waits for a question asked after its own", async () => {
    const t = setup("idle");
    await t.listen();
    t.server.hold.agents = true;
    await t.clock.advance(30_000);
    await t.clock.advance(1_000);
    let shown: string | undefined;
    // Agents are still out, so their fresh request starts after the work's.
    void t.store.refresh().then(() => (shown = t.snap().agents?.[0].state));
    await flush();
    await t.clock.advance(1_000);
    startAndClaim(t)();
    t.server.hold.lanes = true;
    await t.release("agents");
    expect(shown, "the work is being asked once more").toBeUndefined();
    await t.release("lanes");
    expect([shown, t.moves()]).toEqual(["working", [["idle", "working"]]]);
  });

  test("an answer newer than the first side's is checked against a new one from it", async () => {
    const t = setup("busy");
    await t.listen();
    t.server.hold.agents = true;
    // The agent stops, and the question is still on its way when it starts
    // again and claims work.
    await t.agentsAlone(() => (t.server.agents = [{ agent: "a", state: "idle" }]));
    await t.clock.advance(1_000);
    startAndClaim(t)();
    await t.release("agents");
    expect([t.moves(), t.server.calls]).toEqual([[["busy", "working"]], { agents: 3, lanes: 2 }]);
  });

  test("a server that never stops changing is still shown, without a request storm", async () => {
    const clock = fakeHost();
    let agentsCalls = 0;
    let workCalls = 0;
    const store = new LiveStore({
      ...clock.host,
      fetchAgents: async () => ({ agents: [{ agent: "a", state: ++agentsCalls % 2 ? "idle" : "busy" }] }),
      fetchWork: async () => ({ lanes: ++workCalls % 2 ? [] : held() }),
    });
    store.subscribe(() => {});
    store.fast();
    await clock.advance(60_000);
    expect(store.getSnapshot().moves.length).toBeGreaterThanOrEqual(10);
    expect(agentsCalls + workCalls).toBeLessThanOrEqual(40);
  });

  test("nothing is asked for an answer that arrives while hidden", async () => {
    const t = setup("idle");
    await t.listen();
    t.server.hold.agents = true;
    await t.agentsAlone(startAndClaim(t));
    await t.clock.show(false);
    await t.release("agents");
    expect([t.server.calls.lanes, t.moves()]).toEqual([1, []]);
    await t.clock.show(true);
    expect(t.moves()).toEqual([["idle", "working"]]);
  });
});

describe("one true picture after a hidden tab", () => {
  test("what was asked before hiding is not waited for, both are asked again", async () => {
    const t = setup("busy");
    t.server.lanes = held();
    await t.listen();
    t.server.hold.lanes = true;
    await t.clock.advance(60_000);
    await t.clock.advance(1_000);
    // Agents answer first; the newer work request is only queued when the tab hides.
    t.server.agents = [{ agent: "a", state: "idle" }];
    t.server.lanes = [];
    void t.store.refresh();
    await flush();
    await t.clock.show(false);
    await t.release("lanes");
    t.server.hold.lanes = true;
    await t.clock.show(true);
    expect(t.moves(), "the fresh work is still on its way").toEqual([]);
    await t.release("lanes");
    expect(t.moves()).toEqual([["working", "idle"]]);
  });
});

describe("why a move happened", () => {
  test.each([
    ["the lease ran out", "expired", true],
    ["the work was finished", "done", false],
  ])("%s", async (_name, state, leaseEnded) => {
    const t = setup("busy");
    t.server.lanes = held();
    await t.listen();
    t.server.lanes = [{ lane: "h/poc", display_state: state, claim: { agent: "a" }, expires_in_seconds: -1 }];
    await t.poll();
    expect(t.snap().moves.map((m) => [m.from, m.to, m.leaseEnded])).toEqual([["working", "busy", leaseEnded]]);
  });

  test("a lease that runs out between polls says so", async () => {
    const t = setup("idle");
    t.server.lanes = held(10);
    await t.listen();
    await t.clock.advance(10_000);
    expect(t.snap().moves.map((m) => [m.from, m.to, m.leaseEnded])).toEqual([["holding", "idle", true]]);
  });
});
