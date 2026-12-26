import { afterEach, expect, test } from "bun:test";

import { decide, loadRequests, loadWaitingCount } from "./requests-api";

const realFetch = globalThis.fetch;
afterEach(() => {
  globalThis.fetch = realFetch;
});

function answer(body: unknown, status = 200) {
  const calls: { url: string; method: string; body: unknown }[] = [];
  globalThis.fetch = (async (url: string, init?: RequestInit) => {
    calls.push({ url, method: init?.method ?? "GET", body: init?.body ? JSON.parse(String(init.body)) : undefined });
    return new Response(JSON.stringify(body), { status });
  }) as typeof fetch;
  return calls;
}

test("a decision is posted for the request on the card", async () => {
  const calls = answer({ id: "r-hunt-box-1-per 1", status: "decided" });
  await decide("r-hunt-box-1-per 1", { decision: "approve_campaign" });

  expect(calls).toEqual([
    { url: "/api/requests/r-hunt-box-1-per%201/decision", method: "POST", body: { decision: "approve_campaign" } },
  ]);
});

test("a late decision shows what the server said", async () => {
  answer({ error: "the request has expired" }, 409);
  expect(await decide("r-1", { decision: "refuse" })).toEqual({ kind: "failed", message: "the request has expired" });
});

test("the pending list reads its route and keeps a server refusal", async () => {
  const calls = answer({ count: 0, total: 0, requests: [] });
  expect(await loadRequests()).toEqual({ total: 0, requests: [] });
  expect(calls[0]).toEqual({ url: "/api/requests?status=pending", method: "GET", body: undefined });

  answer({ error: "admin only" }, 403);
  await expect(loadRequests()).rejects.toThrow("admin only");
});

test("the waiting count is the server's total, not the length of one page", async () => {
  const calls = answer({ total: 7, requests: [] });
  expect(await loadWaitingCount()).toBe(7);
  expect(calls[0].url).toBe("/api/requests?status=pending&limit=1");
});
