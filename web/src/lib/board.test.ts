import { afterEach, describe, expect, test } from "bun:test";

import { getBoard, type BoardReply } from "./api";
import { BoardSource, openWork, weekOfEndings, type BoardGet } from "./board";
import { fakeHost, flush } from "./test-host";

const START = Date.parse("2026-12-24T12:00:00Z");
const MIN = 60_000;
const at = (min: number) => new Date(START + min * MIN).toISOString();

const entry = (id: string, state = "ready", labels: Record<string, string> = {}, task: object = {}) => ({
  message: { id, channel: "hunts/2026-12-24-example", text: "Record the steps", labels, task: { state, needs: [], claim: null, ...task } },
  replies: 0,
});
const claimedTask = (id: string, min: number) => entry(id, "claimed", {}, { claim: { actor: "zubug:user:hunt+a", until: at(min) } });

type Reply = (path: URL) => unknown;

/** A board over canned bodies: `tasks` for open work, `ended` for endings. */
function setup() {
  const clock = fakeHost(START);
  const server = {
    open: [entry("1")] as object[],
    ended: [] as object[],
    events: [] as object[],
    /** Every request, decoded. */
    asked: [] as string[],
    /** "html": no board; "hang": no answer; any other text: that error. */
    mode: "",
    date: START,
    reply: null as Reply | null,
  };
  const get: BoardGet = async (path) => {
    server.asked.push(decodeURIComponent(path));
    if (server.mode === "html") return null;
    if (server.mode === "hang") return new Promise<never>(() => {});
    if (server.mode) throw new Error(server.mode);
    const url = new URL(path, "https://zubug.example");
    const custom = server.reply?.(url);
    const body =
      custom ??
      (url.pathname.endsWith("/events")
        ? { events: server.events, cursor: "9" }
        : { tasks: url.searchParams.get("state") === "all" ? server.ended : server.open, cursor: "9" });
    return { body: body as BoardReply["body"], date: server.date };
  };
  const source = new BoardSource(clock.host, openWork(clock.host, get));
  const lookups = () => server.asked.filter((p) => p.includes("claimed-by") || p.includes("blocked-by"));
  return { clock, server, get, source, lookups };
}

describe("openWork", () => {
  test("asks for open work, the newest endings, and what ended today and yesterday (UTC)", async () => {
    const t = setup();
    await t.source.read();
    expect(t.server.asked).toEqual([
      "/board/api/tasks?channel=hunts/&limit=500",
      "/board/api/events?channel=hunts/&label=board.task=completed|failed|canceled&last=100",
      "/board/api/tasks?channel=hunts/&limit=500&state=all&label=ended-day=2026-12-24|2026-12-23",
    ]);
  });

  test("reads the next page of a full one with its cursor", async () => {
    const t = setup();
    const full = Array.from({ length: 500 }, (_, i) => entry("p" + i));
    t.server.reply = (url) =>
      url.pathname.endsWith("/tasks") && !url.searchParams.has("state")
        ? url.searchParams.get("after") === "500"
          ? { tasks: [entry("last")], cursor: "501" }
          : { tasks: full, cursor: "500" }
        : null;
    expect((await t.source.read()).items).toHaveLength(501);
  });

  test("does not page past a short answer", async () => {
    const t = setup();
    await t.source.read();
    expect(t.server.asked.filter((p) => p.includes("after="))).toEqual([]);
  });

  test("asks once when a lease ran out, and keeps the answer", async () => {
    const t = setup();
    t.server.open = [entry("7", "ready", { "claimed-by": "a", "claimed-at": at(-60) })];
    t.server.reply = (url) =>
      url.searchParams.getAll("label").includes("claimed-by")
        ? { events: [{ type: "task.expired", createdAt: at(-12), payload: { id: "7" }, message: t.server.open[0] }] }
        : null;
    await t.source.read();
    const again = await t.source.read();
    expect([again.items[0].lapsed, t.lookups()]).toEqual([
      { agent: "a", at: START - 12 * MIN },
      ["/board/api/events?channel=hunts/&label=board.task=ready&label=claimed-by&last=100"],
    ]);
  });

  // `blocked-by` is set after the block, so the block event itself never wore it.
  test("asks when blocked work got stuck, without the label set afterwards", async () => {
    const t = setup();
    t.server.open = [entry("4", "blocked", { "blocked-by": "a" }, { blocked: { kind: null, reason: "r" } })];
    await t.source.read();
    expect(t.server.asked[t.server.asked.length - 1]).toBe("/board/api/events?channel=hunts/&label=board.task=blocked&last=100");
  });

  test("does not ask for times it has no use for", async () => {
    const t = setup();
    await t.source.read();
    expect(t.lookups()).toEqual([]);
  });

  test("takes a clock far from the board's into account", async () => {
    const t = setup();
    t.server.open = [claimedTask("2", 70)];
    t.server.date = START + 60 * MIN;
    expect((await t.source.read()).items[0].leaseEndsAt).toBe(START + 10 * MIN);
  });
});

describe("BoardSource", () => {
  test("a server without a board has no work and no error", async () => {
    const t = setup();
    t.server.mode = "html";
    expect(await t.source.read()).toEqual({ items: [], error: "", at: 0 });
  });

  test("a failing board keeps the last work and says why", async () => {
    const t = setup();
    await t.source.read();
    await t.clock.advance(MIN);
    t.server.mode = "502 from the board";
    const answer = await t.source.read();
    expect([answer.items.map((i) => i.id), answer.error, answer.at]).toEqual([["#1"], "502 from the board", START]);
  });

  test("a claim in old work still runs out", async () => {
    const t = setup();
    t.server.open = [claimedTask("2", 5)];
    await t.source.read();
    t.server.mode = "down";
    await t.clock.advance(6 * MIN);
    expect((await t.source.read()).items[0].state).toBe("ready");
  });

  test("an answer that is not a list of tasks is a failure", async () => {
    const t = setup();
    t.server.reply = () => ({ error: { code: "internal" } });
    expect((await t.source.read()).error).not.toBe("");
  });

  test("gives up on a board that does not answer", async () => {
    const t = setup();
    t.server.mode = "hang";
    const read = t.source.read();
    await t.clock.advance(8_000);
    expect((await read).error).toContain("No answer");
  });

  test("does not make the next read wait for a board that hung", async () => {
    const t = setup();
    t.server.mode = "hang";
    const first = t.source.read();
    await t.clock.advance(8_000);
    await first;
    let answered = false;
    void t.source.read().then(() => (answered = true));
    await flush();
    expect(answered).toBe(true);
  });
});

describe("weekOfEndings", () => {
  test("asks for every UTC day of the last 7 days", async () => {
    const t = setup();
    await new BoardSource(t.clock.host, weekOfEndings(t.clock.host, t.get)).read();
    expect(t.server.asked).toEqual([
      "/board/api/tasks?channel=hunts/&limit=500&state=all&label=ended-day=2026-12-24|2026-12-23|2026-12-22|2026-12-21|2026-12-20|2026-12-19|2026-12-18|2026-12-17",
    ]);
  });

  test("names the days by the board's clock when it is far from the browser's", async () => {
    const t = setup();
    // 13 h ahead: already the next UTC day there.
    t.server.date = START + 13 * 60 * MIN;
    await new BoardSource(t.clock.host, weekOfEndings(t.clock.host, t.get)).read();
    expect(t.server.asked[t.server.asked.length - 1]).toBe(
      "/board/api/tasks?channel=hunts/&limit=500&state=all&label=ended-day=2026-12-25|2026-12-24|2026-12-23|2026-12-22|2026-12-21|2026-12-20|2026-12-19|2026-12-18",
    );
  });

  test("names the days by the board's clock when it is behind the browser's", async () => {
    const t = setup();
    // 13 h behind: still the UTC day before there.
    t.server.date = START - 13 * 60 * MIN;
    await new BoardSource(t.clock.host, weekOfEndings(t.clock.host, t.get)).read();
    expect(t.server.asked[t.server.asked.length - 1]).toBe(
      "/board/api/tasks?channel=hunts/&limit=500&state=all&label=ended-day=2026-12-23|2026-12-22|2026-12-21|2026-12-20|2026-12-19|2026-12-18|2026-12-17|2026-12-16",
    );
  });
});

describe("getBoard", () => {
  const realFetch = globalThis.fetch;
  afterEach(() => {
    globalThis.fetch = realFetch;
  });
  const answer = (body: string, status: number, type: string) => {
    globalThis.fetch = (async () => new Response(body, { status, headers: { "content-type": type } })) as unknown as typeof fetch;
    return getBoard("/board/api/tasks", new AbortController().signal);
  };

  test("the web app's own page, answered with 200, means there is no board", async () => {
    expect(await answer("<!doctype html>", 200, "text/html; charset=utf-8")).toBeNull();
  });

  test.each([
    ["a proxy error without a body", "", 502, ""],
    ["an error page", "<!doctype html>", 500, "text/html"],
    ["text that is not JSON", "nope", 200, "text/plain"],
  ])("%s is a failure", async (_name, body, status, type) => {
    await expect(answer(body, status, type)).rejects.toThrow();
  });

  test("JSON is the board's answer", async () => {
    expect((await answer('{"tasks":[]}', 200, "application/json"))?.body).toEqual({ tasks: [] });
  });
});
