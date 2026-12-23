import { describe, expect, test } from "bun:test";

import { fakeHost, flush } from "@/lib/test-host";

import { ResourceStore } from "./resource-store";

/** A request that answers with the next of `answers`; an Error is thrown. */
function answering(...answers: (string | Error)[]) {
  let asked = 0;
  const load = async () => {
    const answer = answers[Math.min(asked++, answers.length - 1)];
    if (answer instanceof Error) throw answer;
    return answer;
  };
  return { load, asked: () => asked };
}

describe("ResourceStore", () => {
  test("loads as soon as somebody listens", async () => {
    const store = new ResourceStore(fakeHost().host, answering("first").load);

    const stop = store.subscribe(() => {});
    await flush();

    expect(store.getSnapshot()).toMatchObject({ data: "first", error: "" });
    stop();
  });

  test("asks again after a minute, not before", async () => {
    const clock = fakeHost();
    const request = answering("first", "second");
    const store = new ResourceStore(clock.host, request.load);
    const stop = store.subscribe(() => {});
    await flush();

    await clock.advance(59_000);
    const early = request.asked();
    await clock.advance(1_000);

    expect([early, request.asked(), store.getSnapshot().data]).toEqual([1, 2, "second"]);
    stop();
  });

  test("keeps the last data when a later request fails, and says why", async () => {
    const clock = fakeHost();
    const store = new ResourceStore(clock.host, answering("first", new Error("500 /api/overview")).load);
    const stop = store.subscribe(() => {});
    await flush();
    const at = store.getSnapshot().at;

    await clock.advance(60_000);

    expect(store.getSnapshot()).toEqual({ data: "first", error: "500 /api/overview", at });
    stop();
  });

  test("a request that succeeds again clears the error", async () => {
    const store = new ResourceStore(fakeHost().host, answering(new Error("down"), "back").load);
    const stop = store.subscribe(() => {});
    await flush();

    await store.refresh();

    expect(store.getSnapshot()).toMatchObject({ data: "back", error: "" });
    stop();
  });
});
