import { afterAll, afterEach, beforeAll, describe, expect, test } from "bun:test";

import { draftOf, loadTimes, parseDraft, saveTimes, singleFlight, TIME_FIELDS, type TimeDraft } from "./board-times";

const realFetch = globalThis.fetch;
const realWindow = globalThis.window;
beforeAll(() => {
  globalThis.window = new EventTarget() as Window & typeof globalThis;
});
afterEach(() => {
  globalThis.fetch = realFetch;
});
afterAll(() => {
  globalThis.window = realWindow;
});

const TIMES = { claimMinutes: 60, claimWarnMinutes: 20, blockDays: 3, blockWarnHours: 24 };

/** What was sent, in order. */
function answer(body: unknown, status = 200, type = "application/json") {
  const sent: { url: string; init: RequestInit }[] = [];
  globalThis.fetch = (async (url: string, init: RequestInit) => {
    sent.push({ url, init });
    return new Response(typeof body === "string" ? body : JSON.stringify(body), { status, headers: { "content-type": type } });
  }) as unknown as typeof fetch;
  return sent;
}

describe("loadTimes", () => {
  test("reads the four times from the board's settings route", async () => {
    const sent = answer({ ...TIMES, somethingNewer: true });
    expect(await loadTimes()).toEqual(TIMES);
    expect(sent[0].url).toBe("/board/api/zubug/settings");
  });

  test.each([
    ["has no such route", { error: { code: "not_found" } }, 404, "application/json"],
    ["has no board and answers with the app's page", "<!doctype html>", 200, "text/html; charset=utf-8"],
    ["answers without one of the times", { claimMinutes: 60, claimWarnMinutes: 20, blockDays: 3 }, 200, "application/json"],
    ["answers with a time that is not a number", { ...TIMES, blockDays: "3" }, 200, "application/json"],
    ["answers with a fraction", { ...TIMES, claimMinutes: 60.5 }, 200, "application/json"],
    ["answers below the range", { ...TIMES, claimWarnMinutes: 4 }, 200, "application/json"],
    ["answers above the range", { ...TIMES, blockDays: 31 }, 200, "application/json"],
    ["answers with a negative time", { ...TIMES, blockWarnHours: -1 }, 200, "application/json"],
    ["answers with null", "null", 200, "application/json"],
  ])("a server that %s has no times", async (_name, body, status, type) => {
    answer(body, status, type);
    expect(await loadTimes()).toBeNull();
  });

  test("reads times at the ends of their ranges", async () => {
    const ends = { claimMinutes: 10, claimWarnMinutes: 5, blockDays: 1, blockWarnHours: 1 };
    answer(ends);
    expect(await loadTimes()).toEqual(ends);
  });

  test("reads a warning not shorter than its length; Save refuses it", async () => {
    const odd = { claimMinutes: 10, claimWarnMinutes: 30, blockDays: 1, blockWarnHours: 72 };
    answer(odd);
    expect(await loadTimes()).toEqual(odd);
  });

  test.each([500, 502, 401])("status %p is a failure, not a server without the route", async (status) => {
    answer("", status, "text/plain");
    await expect(loadTimes()).rejects.toThrow(String(status));
  });
});

describe("saveTimes", () => {
  test("puts all four times and returns what the server saved", async () => {
    const sent = answer({ ...TIMES, blockDays: 5 });
    expect(await saveTimes({ ...TIMES, blockDays: 7 })).toEqual({ ...TIMES, blockDays: 5 });
    expect([sent[0].url, sent[0].init.method, JSON.parse(String(sent[0].init.body))]).toEqual([
      "/board/api/zubug/settings",
      "PUT",
      { ...TIMES, blockDays: 7 },
    ]);
  });

  test.each([
    ["says why it refused", { error: { code: "invalid", message: "Claim length is too long." } }, 400, "Claim length is too long."],
    ["gives no reason", { error: { code: "operator_only" } }, 403, "Not saved (403)."],
    ["answers with something else", "<!doctype html>", 200, "Not saved (200)."],
  ])("a server that %s saves nothing", async (_name, body, status, message) => {
    answer(body, status);
    await expect(saveTimes(TIMES)).rejects.toThrow(message);
  });
});

describe("parseDraft", () => {
  const draft = (over: Partial<TimeDraft>): TimeDraft => ({ ...draftOf(TIMES), ...over });

  test("a draft of saved times reads back as them", () => {
    expect(parseDraft(draftOf(TIMES))).toEqual({ times: TIMES, errors: {} });
  });

  test.each([
    ["claimMinutes", "10", { claimWarnMinutes: "9" }],
    ["claimMinutes", "60", {}],
    ["claimWarnMinutes", "5", {}],
    ["claimWarnMinutes", "30", {}],
    ["blockDays", "1", { blockWarnHours: "23" }],
    ["blockDays", "30", {}],
    ["blockWarnHours", "1", {}],
    ["blockWarnHours", "72", { blockDays: "30" }],
  ] as const)("%s takes %p", (key, typed, over) => {
    expect(parseDraft(draft({ [key]: typed, ...over })).times?.[key]).toBe(Number(typed));
  });

  test.each([
    ["the claim warning is as long as the claim", { claimMinutes: "10", claimWarnMinutes: "10" }, "claimWarnMinutes", "Must be less than the claim length."],
    ["the claim warning is longer than the claim", { claimMinutes: "10", claimWarnMinutes: "30" }, "claimWarnMinutes", "Must be less than the claim length."],
    ["the block warning is as long as the block", { blockDays: "1", blockWarnHours: "24" }, "blockWarnHours", "Must be less than the block length."],
    ["the block warning is longer than the block", { blockDays: "1", blockWarnHours: "72" }, "blockWarnHours", "Must be less than the block length."],
  ] as const)("parseDraft refuses when %s", (_name, over, key, message) => {
    expect(parseDraft(draft(over))).toEqual({ times: null, errors: { [key]: message } });
  });

  test("a warning just under its length is accepted", () => {
    expect(parseDraft(draft({ claimMinutes: "10", claimWarnMinutes: "9" })).times).toEqual({ ...TIMES, claimMinutes: 10, claimWarnMinutes: 9 });
    expect(parseDraft(draft({ blockDays: "1", blockWarnHours: "23" })).times).toEqual({ ...TIMES, blockDays: 1, blockWarnHours: 23 });
  });

  test.each([
    ["claimMinutes", "9", "10 to 60"],
    ["claimMinutes", "61", "10 to 60"],
    ["claimWarnMinutes", "4", "5 to 30"],
    ["claimWarnMinutes", "31", "5 to 30"],
    ["blockDays", "0", "1 to 30"],
    ["blockDays", "31", "1 to 30"],
    ["blockWarnHours", "0", "1 to 72"],
    ["blockWarnHours", "73", "1 to 72"],
    ["blockDays", "", "1 to 30"],
    ["blockDays", "2.5", "1 to 30"],
    ["blockDays", "-3", "1 to 30"],
  ] as const)("%s refuses %p", (key, typed, range) => {
    expect(parseDraft(draft({ [key]: typed }))).toEqual({ times: null, errors: { [key]: "Use a whole number from " + range + "." } });
  });

  test("the fields are the four of the design, claims first", () => {
    expect(TIME_FIELDS.map((f) => [f.group, f.label, f.unit])).toEqual([
      ["Claims", "Claim length", "min"],
      ["Claims", "Warn before the end", "min"],
      ["Blocks", "Block length", "days"],
      ["Blocks", "Warn before the end", "hours"],
    ]);
  });
});

describe("singleFlight", () => {
  test("a call while one is running does nothing, and a later call runs", async () => {
    let release!: () => void;
    const gate = new Promise<void>((resolve) => {
      release = resolve;
    });
    const sent: number[] = [];
    const send = singleFlight(async (n: number) => {
      sent.push(n);
      await gate;
    });
    const first = send(1);
    const second = send(2);
    release();
    await Promise.all([first, second]);
    expect(sent).toEqual([1]);
    await send(3);
    expect(sent).toEqual([1, 3]);
  });
});
