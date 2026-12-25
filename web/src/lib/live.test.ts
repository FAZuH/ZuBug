import { describe, expect, test } from "bun:test";

import { BoardSource } from "./board";
import { LiveStore, workOf } from "./live";
import { fakeHost, flush } from "./test-host";
import { claimedWork, ranOutWork, workItem } from "./test-work";
import type { WorkItem } from "./work";

/** One piece of work as the server has it when asked: its times count from then. */
type Row = (now: number) => WorkItem;

/** A store over an in-memory server a test can change and break. */
function setup(state = "busy") {
  const clock = fakeHost();
  const server = {
    agents: [{ agent: "a", state }] as Record<string, unknown>[],
    work: [] as Row[],
    /** false: the server has no board. */
    board: true,
    fail: { agents: "", work: "" },
    calls: { agents: 0, work: 0 },
    /** true: answers of this kind wait until `release`. */
    hold: { agents: false, work: false },
    signals: { agents: [] as AbortSignal[], work: [] as AbortSignal[] },
  };
  const waiting = { agents: [] as (() => void)[], work: [] as (() => void)[] };
  const release = async (kind: "agents" | "work") => {
    server.hold[kind] = false;
    for (const send of waiting[kind].splice(0)) send();
    await flush();
  };
  // Like a server: the answer shows the world as it was when asked.
  const answer = async <T>(kind: "agents" | "work", signal: AbortSignal, read: () => () => T) => {
    server.signals[kind].push(signal);
    server.calls[kind]++;
    const body = read();
    const failure = server.fail[kind];
    if (server.hold[kind]) await new Promise<void>((send) => waiting[kind].push(send));
    if (failure) throw new Error(failure);
    return body();
  };
  const store = new LiveStore({
    ...clock.host,
    fetchAgents: (signal) =>
      answer("agents", signal, () => {
        const agents = structuredClone(server.agents);
        return () => ({ agents });
      }),
    fetchWork: (signal) =>
      answer("work", signal, () => {
        const rows = [...server.work];
        const board = server.board;
        return () => (board ? rows.map((row) => row(clock.host.now())) : null);
      }),
  });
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

const held = (seconds = 3600): Row[] => [(now) => claimedWork("h/poc", "a", now + seconds * 1000)];

const ranOut = (): Row[] => [(now) => ranOutWork("h/poc", "a", now - 1000)];

describe("fetching", () => {
  test("one failing side keeps the other", async () => {
    const t = setup();
    t.server.fail.work = "upstream unavailable";
    await t.listen();
    expect([t.snap().agents?.length, t.snap().work, t.snap().workError, t.snap().agentsError]).toEqual([1, null, "upstream unavailable", ""]);
  });

  test("a failing board keeps the last work on screen and says why", async () => {
    const t = setup();
    t.server.work = held();
    await t.listen();
    t.server.fail.work = "502 from the board";
    await t.poll();
    expect([t.snap().work?.map((w) => w.id), t.snap().workError]).toEqual([["h/poc"], "502 from the board"]);
  });

  test("a failed read after \"no board\" shows the error, not \"no board\"", async () => {
    const t = setup();
    t.server.board = false;
    await t.listen();
    expect(t.snap().noBoard).toBe(true);
    t.server.fail.work = "502 from the board";
    await t.poll();
    expect([t.snap().noBoard, t.snap().workError]).toEqual([false, "502 from the board"]);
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
    const store = new LiveStore({ ...clock.host, fetchAgents: async () => ({ error: "nope" }), fetchWork: async () => [] });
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
    const store = new LiveStore({ ...clock.host, fetchAgents: slow, fetchWork: async () => [] });
    store.subscribe(() => {});
    store.fast();
    await clock.advance(14_000);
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
    expect(t.server.calls).toEqual({ agents: 3, work: 2 });
  });

  test("fast pace: agents every 5s, work every 10s, until released", async () => {
    const t = setup();
    await t.listen();
    const release = t.store.fast();
    await t.clock.advance(20_000);
    expect(t.server.calls).toEqual({ agents: 5, work: 3 });
    release();
    await t.clock.advance(20_000);
    expect(t.server.calls).toEqual({ agents: 5, work: 3 });
  });

  test("nothing is asked while hidden, and at once when shown", async () => {
    const t = setup();
    await t.listen();
    await t.clock.show(false);
    await t.clock.advance(300_000);
    await t.store.refresh();
    expect(t.server.calls).toEqual({ agents: 1, work: 1 });
    await t.clock.show(true);
    expect(t.server.calls).toEqual({ agents: 2, work: 2 });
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
    t.server.work = held();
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
    t.server.work = held();
    await t.poll();
    await t.poll();
    expect(t.moves()).toEqual([["busy", "working"]]);
  });

  test("none when the work request fails, even after the lease would have ended", async () => {
    const t = setup("idle");
    t.server.work = held(20);
    await t.listen();
    t.server.fail.work = "upstream unavailable";
    await t.poll();
    await t.clock.advance(60_000);
    expect(t.moves()).toEqual([]);
  });

  test("none when the work request comes back with other claims", async () => {
    const t = setup();
    t.server.fail.work = "upstream unavailable";
    await t.listen();
    t.server.fail.work = "";
    t.server.work = held();
    await t.poll();
    expect([t.snap().agents?.[0].state, t.moves()]).toEqual(["working", []]);
  });

  test("a change of presence still moves while the work is failing", async () => {
    const t = setup();
    t.server.work = held();
    await t.listen();
    t.server.fail.work = "upstream unavailable";
    await t.poll();
    t.server.agents = [{ agent: "a", state: "idle" }];
    await t.poll();
    expect(t.moves()).toEqual([["working", "holding"]]);
  });

  test("a lease that ends between polls moves the agent", async () => {
    const t = setup("idle");
    t.server.work = held(10);
    await t.listen();
    t.server.work = ranOut();
    await t.clock.advance(10_000);
    expect([t.moves(), t.snap().work?.[0].state, t.server.calls.work]).toEqual([[["holding", "idle"]], "ready", 2]);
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
    t.server.work = [];
  };
  const startAndClaim = (t: ReturnType<typeof setup>) => () => {
    t.server.agents = [{ agent: "a", state: "busy" }];
    t.server.work = held();
  };

  test.each(["agentsAlone", "workAlone"] as const)("finish and stop at once is one move (%s sees it first)", async (first) => {
    const t = setup("busy");
    t.server.work = held();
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
    t.server.work = held();
    await t.listen();
    await t.agentsAlone(() => (t.server.agents = [{ agent: "a", state: "idle" }]));
    expect(t.moves()).toEqual([["working", "holding"]]);
  });

  test("only finishes: working to busy", async () => {
    const t = setup("busy");
    t.server.work = held();
    await t.listen();
    await t.workAlone(() => (t.server.work = []));
    expect(t.moves()).toEqual([["working", "busy"]]);
  });

  test("a change asks the other side once, at once", async () => {
    const t = setup("idle");
    await t.listen();
    await t.agentsAlone(startAndClaim(t));
    expect(t.server.calls).toEqual({ agents: 2, work: 2 });
  });

  test("the other side fails: the move is made and the error is set", async () => {
    const t = setup("busy");
    t.server.work = held();
    await t.listen();
    await t.agentsAlone(() => {
      t.server.agents = [{ agent: "a", state: "idle" }];
      t.server.fail.work = "upstream unavailable";
    });
    expect([t.moves(), t.snap().workError]).toEqual([[["working", "holding"]], "upstream unavailable"]);
  });

  test("the other side never answers: the move comes with the next answer of the first", async () => {
    const t = setup("busy");
    t.server.work = held();
    await t.listen();
    await t.agentsAlone(() => {
      t.server.agents = [{ agent: "a", state: "idle" }];
      t.server.hold.work = true;
    });
    expect(t.moves(), "held back while the work is on its way").toEqual([]);
    await t.clock.advance(5_000);
    expect(t.moves(), "shown with the next agents answer").toEqual([["working", "holding"]]);
  });

  test("a change on both sides during refresh resolves it with one move", async () => {
    const t = setup("busy");
    t.server.work = held();
    await t.listen();
    finishAndStop(t)();
    await t.store.refresh();
    expect(t.moves()).toEqual([["working", "idle"]]);
  });

  test("refresh resolves only when the newer data is shown", async () => {
    const t = setup("idle");
    await t.listen();
    t.server.hold.work = true;
    await t.clock.advance(60_000);
    await t.clock.advance(1_000);
    startAndClaim(t)();
    t.server.hold.work = false;
    let shown: string | undefined;
    void t.store.refresh().then(() => (shown = t.snap().agents?.[0].state));
    await flush();
    expect(shown, "the work request from before the refresh is still out").toBeUndefined();
    await t.release("work");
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
    t.server.hold.work = true;
    await t.release("agents");
    expect(shown, "the work is being asked once more").toBeUndefined();
    await t.release("work");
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
    expect([t.moves(), t.server.calls]).toEqual([[["busy", "working"]], { agents: 3, work: 2 }]);
  });

  test("a server that never stops changing is still shown, without a request storm", async () => {
    const clock = fakeHost();
    let agentsCalls = 0;
    let workCalls = 0;
    const store = new LiveStore({
      ...clock.host,
      fetchAgents: async () => ({ agents: [{ agent: "a", state: ++agentsCalls % 2 ? "idle" : "busy" }] }),
      fetchWork: async () => (++workCalls % 2 ? [] : held().map((row) => row(clock.host.now()))),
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
    expect([t.server.calls.work, t.moves()]).toEqual([1, []]);
    await t.clock.show(true);
    expect(t.moves()).toEqual([["idle", "working"]]);
  });
});

describe("one true picture after a hidden tab", () => {
  test("what was asked before hiding is not waited for, both are asked again", async () => {
    const t = setup("busy");
    t.server.work = held();
    await t.listen();
    t.server.hold.work = true;
    await t.clock.advance(60_000);
    await t.clock.advance(1_000);
    // Agents answer first; the newer work request is only queued when the tab hides.
    t.server.agents = [{ agent: "a", state: "idle" }];
    t.server.work = [];
    void t.store.refresh();
    await flush();
    await t.clock.show(false);
    await t.release("work");
    t.server.hold.work = true;
    await t.clock.show(true);
    expect(t.moves(), "the fresh work is still on its way").toEqual([]);
    await t.release("work");
    expect(t.moves()).toEqual([["working", "idle"]]);
  });
});

describe("why a move happened", () => {
  test.each([
    ["the lease ran out", ranOut, true],
    ["the work was finished", (): Row[] => [() => workItem("h/poc", { state: "done" })], false],
  ])("%s", async (_name, after, leaseEnded) => {
    const t = setup("busy");
    t.server.work = held();
    await t.listen();
    t.server.work = after();
    await t.poll();
    expect(t.snap().moves.map((m) => [m.from, m.to, m.leaseEnded])).toEqual([["working", "busy", leaseEnded]]);
  });

  test("a lease that runs out between polls says so", async () => {
    const t = setup("idle");
    t.server.work = held(10);
    await t.listen();
    t.server.work = ranOut();
    await t.clock.advance(10_000);
    expect(t.snap().moves.map((m) => [m.from, m.to, m.leaseEnded])).toEqual([["holding", "idle", true]]);
  });
});

describe("a lease that reaches its end", () => {
  // An idle agent holding work whose lease ends 10 s after the first load.
  const holding = async () => {
    const t = setup("idle");
    t.server.work = held(10);
    await t.listen();
    await t.clock.advance(9_500);
    return t;
  };
  const made = (t: ReturnType<typeof setup>) => t.snap().moves.map((m) => [m.from, m.to, m.leaseEnded]);

  test("renewed in the last second: no move and nothing ran out", async () => {
    const t = await holding();
    t.server.work = held(3600);
    await t.clock.advance(5_000);
    expect([made(t), t.snap().work?.[0].lapsed, t.snap().agents?.[0].state, t.server.calls.work]).toEqual([[], null, "holding", 2]);
  });

  test("really ended: one move that says so", async () => {
    const t = await holding();
    t.server.work = ranOut();
    await t.clock.advance(5_000);
    expect([made(t), t.snap().work?.[0].lapsed?.agent, t.server.calls.work]).toEqual([[["holding", "idle", true]], "a", 2]);
  });

  test("a renewed lease is asked about again at its new end", async () => {
    const t = await holding();
    t.server.work = held(20);
    await t.clock.advance(5_000);
    t.server.work = ranOut();
    await t.clock.advance(16_000);
    expect([t.server.calls.work, t.snap().work?.[0].lapsed?.agent]).toEqual([3, "a"]);
  });

  test("the agent stopped as the lease ran out: no state in between", async () => {
    const t = setup("busy");
    t.server.work = held(10);
    await t.listen();
    await t.clock.advance(9_500);
    t.server.agents = [{ agent: "a", state: "idle" }];
    t.server.work = ranOut();
    await t.clock.advance(5_000);
    expect(made(t)).toEqual([["working", "idle", true]]);
  });

  test("a hidden tab does not ask, coming back does", async () => {
    const t = setup("idle");
    t.server.work = held(10);
    await t.listen();
    await t.clock.advance(9_000);
    // An agents request is out when the tab is hidden; its answer comes after the end.
    t.server.hold.agents = true;
    t.store.fast();
    await t.clock.show(false);
    await t.clock.advance(2_000);
    await t.release("agents");
    expect(t.server.calls.work).toBe(1);
    await t.clock.show(true);
    expect(t.server.calls.work).toBe(2);
  });

  test("until the answer is there the claim stands, with no end", async () => {
    const t = await holding();
    t.server.hold.work = true;
    await t.clock.advance(5_000);
    expect([made(t), t.snap().agents?.[0].state, t.snap().work?.[0].holder?.agent, t.snap().work?.[0].leaseEndsAt]).toEqual([[], "holding", "a", null]);
  });

  test("an agents answer in that moment does not end it either", async () => {
    const t = await holding();
    t.server.hold.work = true;
    t.store.fast();
    await t.clock.advance(10_000);
    expect([made(t), t.snap().agents?.[0].state]).toEqual([[], "holding"]);
  });

  test("the request fails: the clock decides", async () => {
    const t = await holding();
    t.server.fail.work = "upstream unavailable";
    await t.clock.advance(5_000);
    expect([made(t), t.snap().work?.[0].state, t.snap().workError]).toEqual([[["holding", "idle", true]], "ready", "upstream unavailable"]);
  });

  test("the request runs into the time limit: the clock decides", async () => {
    const t = await holding();
    t.server.hold.work = true;
    await t.clock.advance(16_000);
    expect([made(t), t.snap().workError]).toEqual([[["holding", "idle", true]], "No answer from the server for 15 seconds."]);
  });

  test.each([1, 0.4])("the server keeps saying %d s are left: asked once, no loop", async (left) => {
    const t = await holding();
    t.server.work = held(left);
    await t.clock.advance(30_000);
    expect([t.server.calls.work, made(t), t.snap().agents?.[0].state]).toEqual([2, [], "holding"]);
  });

  test("ten leases that end together: one request", async () => {
    const t = setup("idle");
    const ids = Array.from({ length: 10 }, (_, i) => "h/poc-" + i);
    t.server.work = ids.map((id) => (now) => claimedWork(id, "a", now + 10_000));
    await t.listen();
    t.server.work = ids.map((id) => (now) => ranOutWork(id, "a", now - 1000));
    await t.clock.advance(30_000);
    expect([t.server.calls.work, t.snap().work?.filter((w) => w.lapsed).length]).toEqual([2, 10]);
  });
});

describe("a request that never answers", () => {
  test.each(["agents", "work"] as const)("for %s is cancelled after 15 s, keeps the data and says so", async (kind) => {
    const t = setup();
    await t.listen();
    const error = () => (kind === "agents" ? t.snap().agentsError : t.snap().workError);
    t.server.hold[kind] = true;
    void t.store.refresh();
    await t.clock.advance(14_500);
    expect([error(), t.server.signals[kind][1].aborted]).toEqual(["", false]);
    await t.clock.advance(500);
    expect([error(), t.server.signals[kind][1].aborted, t.snap().agents?.length]).toEqual(["No answer from the server for 15 seconds.", true, 1]);
  });

  test("the next poll asks again", async () => {
    const t = setup();
    await t.listen();
    t.server.hold.agents = true;
    void t.store.refresh();
    await t.clock.advance(16_000);
    t.server.hold.agents = false;
    await t.clock.advance(30_000);
    expect([t.server.calls.agents, t.snap().agentsError]).toEqual([3, ""]);
  });

  test("an answer in time leaves no timer behind", async () => {
    const t = setup();
    const stop = await t.listen();
    stop();
    expect(t.clock.timers()).toBe(0);
  });
});

describe("a server without a board", () => {
  const overBoard = (load: () => Promise<WorkItem[] | null>) => {
    const clock = fakeHost();
    const source = new BoardSource(clock.host, load);
    const store = new LiveStore({
      ...clock.host,
      fetchAgents: async () => ({ agents: [{ agent: "a", state: "busy" }] }),
      fetchWork: async () => workOf(await source.read()),
    });
    const listen = async () => {
      store.subscribe(() => {});
      await flush();
    };
    const poll = async () => {
      await store.refresh();
      await flush();
    };
    const seen = () => [store.getSnapshot().noBoard, store.getSnapshot().work, store.getSnapshot().workError];
    return { store, listen, poll, seen };
  };

  test("says so, instead of showing an empty list of work", async () => {
    const t = overBoard(async () => null);
    await t.listen();
    expect(t.seen()).toEqual([true, null, ""]);
  });

  test("a failing board is not a missing one", async () => {
    const t = overBoard(async () => {
      throw new Error("502 from the board");
    });
    await t.listen();
    expect(t.seen()).toEqual([false, null, "502 from the board"]);
  });

  test("a board with no work is not a missing one", async () => {
    const t = overBoard(async () => []);
    await t.listen();
    expect(t.seen()).toEqual([false, [], ""]);
  });

  test("is forgotten once the board answers, and nobody walks for it", async () => {
    let answer: WorkItem[] | null = null;
    const t = overBoard(async () => answer);
    await t.listen();
    answer = [claimedWork("#1", "a", Number.MAX_SAFE_INTEGER)];
    await t.poll();
    expect([t.store.getSnapshot().noBoard, t.store.getSnapshot().agents?.[0].state, t.store.getSnapshot().moves]).toEqual([false, "working", []]);
  });
});
